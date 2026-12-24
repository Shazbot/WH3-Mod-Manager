//! What changed inside a file: DB and loc rows, XML references, and the dispatch to the model and texture
//! comparisons.
use std::collections::HashMap;

use super::{dds, payload, rmv2, Packs};
use crate::context::Context;
use crate::error::{Code, Result};
use crate::object;
use crate::policy::pack_file_path_key;
use crate::references::rows::diagnostic;
use crate::references::store::decode_text;
use crate::references::xml::{extract, Reference};
use crate::tables::{load_packed_table, parse_db_table_path, table_rows, LoadedTable};
use crate::value::Value;

type Compared = (Option<Value>, Vec<Value>);

fn is_table(key: &str) -> bool {
    key.ends_with(".loc") || parse_db_table_path(key).is_some()
}

/// `semanticDiffForFile`: what changed inside a changed file, if its kind can be read, and the warnings about it.
pub(super) fn compare(
    context: &Context,
    packs: &Packs,
    before: usize,
    after: usize,
    details: bool,
) -> Result<Compared> {
    let (before_name, after_name) = (
        &packs.before.entry(before).name,
        &packs.after.entry(after).name,
    );
    let (before_key, after_key) = (
        pack_file_path_key(before_name),
        pack_file_path_key(after_name),
    );
    let mut diagnostics = Vec::new();
    let read = || -> Result<(Vec<u8>, Vec<u8>)> {
        Ok((
            payload(context, &packs.before, before)?,
            payload(context, &packs.after, after)?,
        ))
    };
    if before_key.ends_with(".dds") || after_key.ends_with(".dds") {
        if !details {
            return Ok((None, diagnostics));
        }
        let value = dds::compare(context, read(), before_name, &mut diagnostics)?;
        return Ok((Some(value), diagnostics));
    }
    if is_table(&before_key) || is_table(&after_key) {
        let unavailable = object!("type" => "db-rows", "available" => false);
        let load = || -> Result<Option<Value>> {
            let (old, new) = read()?;
            let old = load_packed_table(before_name, &old)?;
            let new = load_packed_table(after_name, &new)?;
            tables(&old, &new, details)
        };
        let value = match load() {
            Ok(Some(value)) => value,
            Ok(None) => {
                diagnostics.push(diagnostic(
                    "DB_SCHEMA_MISMATCH",
                    "DB semantic comparison was skipped because table versions or field layouts differ",
                    Some(before_name),
                ));
                unavailable
            }
            Err(error) if error.code == Code::Cancelled => return Err(error),
            Err(error) => {
                let code = match error.code {
                    Code::Unsupported => "DB_SCHEMA_UNAVAILABLE",
                    _ => "DB_PARSE_FAILED",
                };
                diagnostics.push(diagnostic(code, error.message, Some(before_name)));
                unavailable
            }
        };
        return Ok((Some(value), diagnostics));
    }
    let extension = before_name.to_lowercase();
    if extension.ends_with(".rigid_model_v2") {
        let value = rmv2::compare(read(), before_name, details, &mut diagnostics)?;
        return Ok((Some(value), diagnostics));
    }
    if ![".variantmeshdefinition", ".wsmodel", ".xml.material"]
        .iter()
        .any(|suffix| extension.ends_with(suffix))
    {
        return Ok((None, diagnostics));
    }
    let value = match read() {
        Ok((old, new)) => references(&old, &new, details, before_name, &mut diagnostics),
        Err(error) if error.code == Code::Cancelled => return Err(error),
        Err(error) => {
            diagnostics.push(diagnostic(
                "XML_PARSE_FAILED",
                error.message,
                Some(before_name),
            ));
            object!("type" => "xml-references", "available" => false)
        }
    };
    Ok((Some(value), diagnostics))
}

/// Items and how often each occurs, in the order they were first seen.
struct Counted<'v> {
    order: Vec<String>,
    values: HashMap<String, (usize, &'v Value)>,
}

impl<'v> Counted<'v> {
    fn new(items: impl IntoIterator<Item = (String, &'v Value)>) -> Self {
        let mut counted = Counted {
            order: Vec::new(),
            values: HashMap::new(),
        };
        for (key, value) in items {
            match counted.values.get_mut(&key) {
                Some(found) => *found = (found.0 + 1, value),
                None => {
                    counted.order.push(key.clone());
                    counted.values.insert(key, (1, value));
                }
            }
        }
        counted
    }

    /// What this has more of than `other`: the number, and the items when asked for.
    fn surplus(&self, other: &Counted, details: bool) -> (usize, Vec<Value>) {
        let mut total = 0;
        let mut items = Vec::new();
        for key in &self.order {
            let (count, value) = self.values[key];
            let delta = count.saturating_sub(other.values.get(key).map_or(0, |found| found.0));
            total += delta;
            if details {
                items.extend(std::iter::repeat_n(value, delta).cloned());
            }
        }
        (total, items)
    }
}

fn row_object(table: &LoadedTable, row: &[Value]) -> Value {
    Value::Obj(
        table
            .version
            .fields
            .iter()
            .zip(row)
            .map(|(field, cell)| (field.name.clone(), cell.clone()))
            .collect(),
    )
}

fn multiset(before: &[Value], after: &[Value], details: bool, duplicate_keys: bool) -> Value {
    let count = |rows: &'_ [Value]| -> Vec<String> { rows.iter().map(Value::to_json).collect() };
    let (old_keys, new_keys) = (count(before), count(after));
    let old = Counted::new(old_keys.into_iter().zip(before));
    let new = Counted::new(new_keys.into_iter().zip(after));
    let (added_count, added) = new.surplus(&old, details);
    let (deleted_count, deleted) = old.surplus(&new, details);
    let mut value = object!("type" => "db-rows", "mode" => "whole-row-multiset");
    if details {
        value.set("added", added);
        value.set("deleted", deleted);
        value.set("modified", Value::Arr(Vec::new()));
    }
    value.set("addedCount", added_count);
    value.set("deletedCount", deleted_count);
    value.set("modifiedCount", 0);
    if duplicate_keys {
        value.set("duplicateKeys", true);
    }
    value
}

/// `semanticDbDiff`; none when the two tables do not have the same layout.
fn tables(before: &LoadedTable, after: &LoadedTable, details: bool) -> Result<Option<Value>> {
    let (old, new) = (&before.version, &after.version);
    let same =
        old.version == new.version
            && old.fields.len() == new.fields.len()
            && old.fields.iter().zip(&new.fields).all(|(a, b)| {
                a.name == b.name && a.field_type == b.field_type && a.is_key == b.is_key
            });
    if before.is_loc != after.is_loc || !same {
        return Ok(None);
    }
    let before_cells = table_rows(before)?;
    let after_cells = table_rows(after)?;
    let keys: Vec<usize> = old
        .fields
        .iter()
        .enumerate()
        .filter(|(_, field)| match before.is_loc {
            true => field.name == "key",
            false => field.is_key,
        })
        .map(|(column, _)| column)
        .collect();
    let objects = |rows: &[Vec<Value>]| -> Vec<Value> {
        rows.iter().map(|row| row_object(before, row)).collect()
    };
    if keys.is_empty() {
        return Ok(Some(multiset(
            &objects(&before_cells),
            &objects(&after_cells),
            details,
            false,
        )));
    }
    let key_of = |row: &[Value]| {
        Value::Arr(keys.iter().map(|&column| row[column].clone()).collect()).to_json()
    };
    // By key, in order; none when a key occurs twice.
    let keyed = |rows: &[Vec<Value>]| -> Option<(Vec<String>, HashMap<String, usize>)> {
        let mut order = Vec::with_capacity(rows.len());
        let mut at = HashMap::with_capacity(rows.len());
        for (position, row) in rows.iter().enumerate() {
            let key = key_of(row);
            if at.insert(key.clone(), position).is_some() {
                return None;
            }
            order.push(key);
        }
        Some((order, at))
    };
    let (Some((old_order, old_keys)), Some((new_order, new_keys))) =
        (keyed(&before_cells), keyed(&after_cells))
    else {
        return Ok(Some(multiset(
            &objects(&before_cells),
            &objects(&after_cells),
            details,
            true,
        )));
    };
    let (mut added, mut deleted, mut modified) = (Vec::new(), Vec::new(), Vec::new());
    let (mut added_count, mut deleted_count, mut modified_count) = (0, 0, 0);
    for key in &new_order {
        let row = &after_cells[new_keys[key]];
        let Some(&previous) = old_keys.get(key) else {
            added_count += 1;
            if details {
                added.push(row_object(before, row));
            }
            continue;
        };
        let previous = &before_cells[previous];
        let changes: Vec<usize> = (0..old.fields.len())
            .filter(|&column| previous[column] != row[column])
            .collect();
        if changes.is_empty() {
            continue;
        }
        modified_count += 1;
        if details {
            let key: Vec<(String, Value)> = keys
                .iter()
                .map(|&column| (old.fields[column].name.clone(), row[column].clone()))
                .collect();
            let fields: Vec<Value> = changes
                .into_iter()
                .map(|column| {
                    object!(
                        "field" => &old.fields[column].name,
                        "before" => previous[column].clone(),
                        "after" => row[column].clone(),
                    )
                })
                .collect();
            modified.push(object!("key" => Value::Obj(key), "fields" => fields));
        }
    }
    for key in &old_order {
        if !new_keys.contains_key(key) {
            deleted_count += 1;
            if details {
                deleted.push(row_object(before, &before_cells[old_keys[key]]));
            }
        }
    }
    let mut value = object!("type" => "db-rows", "mode" => "schema-key");
    if details {
        value.set("added", added);
        value.set("deleted", deleted);
        value.set("modified", modified);
    }
    value.set("addedCount", added_count);
    value.set("deletedCount", deleted_count);
    value.set("modifiedCount", modified_count);
    Ok(Some(value))
}

/// The reference objects of a document with what makes two of them the same.
fn identified(references: &[Reference], supported: bool) -> Vec<(String, Value)> {
    references
        .iter()
        .map(|reference| {
            let conditional = reference.conditional.as_ref().map(|c| c.value());
            let identity = Value::Arr(vec![
                Value::from(pack_file_path_key(&reference.path)),
                Value::from(&reference.location),
                Value::from(&reference.source_field),
                Value::from(match supported {
                    true => reference.relationship(),
                    false => "unsupported",
                }),
                conditional.clone().unwrap_or(Value::Null),
            ])
            .to_json();
            let mut value = object!("path" => &reference.path);
            if supported {
                value.set("extension", reference.extension);
            }
            value.set("location", &reference.location);
            value.set("sourceField", &reference.source_field);
            if supported {
                value.set("relationship", reference.relationship());
            }
            if let Some(conditional) = conditional {
                value.set("conditional", conditional);
            }
            (identity, value)
        })
        .collect()
}

/// Added and removed references between two lists.
fn difference(
    before: &[(String, Value)],
    after: &[(String, Value)],
    details: bool,
) -> ((usize, Vec<Value>), (usize, Vec<Value>)) {
    let old = Counted::new(before.iter().map(|(key, value)| (key.clone(), value)));
    let new = Counted::new(after.iter().map(|(key, value)| (key.clone(), value)));
    (new.surplus(&old, details), old.surplus(&new, details))
}

fn references(
    before: &[u8],
    after: &[u8],
    details: bool,
    name: &str,
    diagnostics: &mut Vec<Value>,
) -> Value {
    let old = extract(&decode_text(before));
    let new = extract(&decode_text(after));
    if old.error.is_some() || new.error.is_some() {
        diagnostics.push(diagnostic(
            "XML_PARSE_FAILED",
            "XML reference comparison was skipped because a document is invalid",
            Some(name),
        ));
        return object!("type" => "xml-references", "available" => false);
    }
    if !old.unsupported.is_empty() || !new.unsupported.is_empty() {
        diagnostics.push(diagnostic(
            "UNSUPPORTED_XML_REFERENCES",
            "Some XML references use unsupported extensions and were excluded from semantic reference comparison",
            Some(name),
        ));
    }
    let (added, removed) = difference(
        &identified(&old.references, true),
        &identified(&new.references, true),
        details,
    );
    let (unsupported_added, unsupported_removed) = difference(
        &identified(&old.unsupported, false),
        &identified(&new.unsupported, false),
        details,
    );
    let mut value = object!(
        "type" => "xml-references",
        "semanticScope" => "supportedReferences",
        "addedCount" => added.0,
        "removedCount" => removed.0,
        "unsupportedAddedCount" => unsupported_added.0,
        "unsupportedRemovedCount" => unsupported_removed.0,
    );
    if details {
        value.set("added", added.1);
        value.set("removed", removed.1);
        value.set("unsupportedAdded", unsupported_added.1);
        value.set("unsupportedRemoved", unsupported_removed.1);
    }
    value
}

/// `semanticRecordPreview`: the counts of a comparison and a page of its records.
pub(super) fn preview(semantic: &Value, offset: usize, limit: usize) -> Value {
    let get = |key: &str| semantic.get(key).cloned().unwrap_or(Value::Undefined);
    let number = |key: &str| match semantic.get(key) {
        Some(Value::Num(number)) => Some(*number),
        _ => None,
    };
    let groups = [
        "added",
        "deleted",
        "removed",
        "modified",
        "unsupportedAdded",
        "unsupportedRemoved",
        "mipComparisons",
    ];
    let records = groups.iter().flat_map(|&kind| {
        let items = match semantic.get(kind) {
            Some(Value::Arr(items)) => items.as_slice(),
            _ => &[],
        };
        items.iter().map(move |record| (kind, record))
    });
    let total = number("addedCount").unwrap_or(0.0)
        + number("deletedCount")
            .or_else(|| number("removedCount"))
            .unwrap_or(0.0)
        + number("modifiedCount").unwrap_or(0.0)
        + number("unsupportedAddedCount").unwrap_or(0.0)
        + number("unsupportedRemovedCount").unwrap_or(0.0)
        + number("mipComparisonCount").unwrap_or(0.0);
    let page: Vec<Value> = records
        .skip(offset)
        .take(limit)
        .map(|(kind, record)| object!("kind" => kind, "record" => record.clone()))
        .collect();
    let mut value = Value::Obj(
        [
            "type",
            "mode",
            "semanticScope",
            "available",
            "complete",
            "header",
            "pixelComparison",
            "reason",
            "skippedMips",
            "mipComparisonCount",
            "addedCount",
            "deletedCount",
            "removedCount",
            "modifiedCount",
            "unsupportedAddedCount",
            "unsupportedRemovedCount",
            "lodAddedCount",
            "lodRemovedCount",
            "partAddedCount",
            "partRemovedCount",
            "vertexChangedCount",
            "positionChangedCount",
            "uvChangedCount",
            "indexChangedCount",
            "materialChangedCount",
            "textureSlotChangedCount",
            "textureSlotAddedCount",
            "textureSlotRemovedCount",
            "parameterChangedCount",
            "duplicateKeys",
        ]
        .iter()
        .map(|&key| (key.to_string(), get(key)))
        .collect(),
    );
    let more = (offset as f64) + (limit as f64) < total;
    value.set("totalRecords", total);
    value.set("semanticOffset", offset);
    value.set("semanticLimit", limit);
    value.set("recordPreview", page);
    value.set(
        "semanticNextOffset",
        if more {
            Value::from(offset + limit)
        } else {
            Value::Null
        },
    );
    value.set("semanticHasMore", more);
    value
}
