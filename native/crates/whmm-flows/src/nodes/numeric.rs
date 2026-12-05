//! The numeric family: `numericadjustment`, `mathmax`, `mathceil` and `mergechanges` (`nodeExecutor.ts`), over the
//! `ChangedColumnSelection` model of `changed.rs`.
//!
//! Hazards kept (read in full before porting):
//! * A cell is adjusted when its column is selected and `parseFloat(resolvedKeyValue.replace(/[^\d.-]/g, ""))` is a
//!   number, whatever the column's type: a text cell `wh_inf_2` becomes `2` and is then adjusted (`val` becomes a JS
//!   number in a text cell). A failing formula leaves the cell as it was.
//! * With several inputs, `numericadjustment` merges the columns of equal `tableName|fileName` and rebuilds `data`
//!   from a `Map` keyed by column name: one entry per column survives (the LAST of the first input's, then the first
//!   seen of later inputs). A single input keeps its `data` intact.
//! * The merge of Math Max / Math Ceil / Merge Changes replaces the cells of the selected columns by row identity (the
//!   key columns; else every column that is not selected), appends unknown rows, and rewrites `data` through a Map built
//!   once, so a column the map did not know is appended again for every repeat.
//! * The Math Max / Ceil `appliedFormula` strings are `Math.max(x, <n>)` and `Math.ceil(x)`; Merge Changes says
//!   `Merged <n> inputs`.
//! * Every table read through a node here records its partial-file taint (default result taint).
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::changed::{AdjCell, Adjusted, ChangedData, SourceTable};
use crate::data::{ColumnSelectionData, ColumnTable, FlowData};
use crate::executor::NodeCall;
use crate::formula::evaluate_formula;
use crate::js_coerce::{js_trim, parse_float};
use crate::json::Json;
use crate::model::{InputData, NodeResult};
use crate::tables::{partial_source, TableEntry};
use crate::taint::TaintScope;
use whmm_core::js::number_to_string;

/// The inputs as the TypeScript sees them: an array, or `[input]` (`null` is one missing input).
fn inputs_of(input: &InputData<FlowData>) -> Vec<Option<&FlowData>> {
    match input {
        InputData::Null => vec![None],
        InputData::One(payload) => vec![Some(payload)],
        InputData::List(items) => items.iter().map(Option::as_ref).collect(),
        InputData::NativePatchInputs(_) => vec![None],
    }
}

fn note_partial(scope: &mut TaintScope, column: &ColumnTable) {
    let base = column.source_table.base();
    if base.is_partial() {
        scope.record_partial_file(partial_source(base, None));
    }
}

/// `/[^\d.-]/g` removed, then `parseFloat`.
fn numeric_value(text: &str) -> f64 {
    let kept: String = text.chars().filter(|ch| ch.is_ascii_digit() || *ch == '.' || *ch == '-').collect();
    parse_float(&kept)
}

/// Applies `change` to the selected columns of every column table that has schema rows, on fresh copies.
fn apply_to_columns(scope: &mut TaintScope, data: &mut ColumnSelectionData, change: &dyn Fn(f64) -> Option<f64>) {
    let ColumnSelectionData { columns, source_tables, .. } = data;
    for column in columns.iter_mut() {
        let base = Arc::clone(column.source_table.base());
        if !(base.table_schema.is_some() && base.rows.is_some()) {
            continue;
        }
        note_partial(scope, column);
        let selected: HashSet<&str> = column.selected_columns.iter().map(String::as_str).collect();
        let mut table = column.source_table.to_adjustable();
        for row in table.rows.iter_mut() {
            for (index, cell) in row.iter_mut().enumerate() {
                if !selected.contains(table.base.cell_name(index, &cell.cell)) {
                    continue;
                }
                let resolved = match &cell.adjusted {
                    Some(adjusted) => adjusted.resolved.clone(),
                    None => table.base.resolved(&cell.cell),
                };
                let number = numeric_value(&resolved);
                if number.is_nan() {
                    continue;
                }
                if let Some(result) = change(number) {
                    cell.adjusted = Some(Adjusted { resolved: number_to_string(result), val: result });
                }
            }
        }
        let old = column.source_table.clone();
        let new = Arc::new(table);
        rebind(source_tables, &old, &new);
        column.source_table = SourceTable::Adjusted(new);
    }
}

/// A table reached from a column and from `sourceTables` is one object in TypeScript (`structuredClone` keeps the
/// sharing), so a change to the column's table shows in the `sourceTables` entry that was the same object.
fn rebind(entries: &mut [Arc<TableEntry>], old: &SourceTable, new: &Arc<crate::changed::AdjTable>) {
    for entry in entries.iter_mut() {
        let same = match old {
            SourceTable::Plain(plain) => entry.adjusted.is_none() && Arc::ptr_eq(&entry.table, plain),
            SourceTable::Adjusted(adjusted) => entry.adjusted.as_ref().is_some_and(|shared| Arc::ptr_eq(shared, adjusted)),
        };
        if same {
            *entry = Arc::new(TableEntry {
                name: entry.name.clone(),
                file_name: entry.file_name.clone(),
                source_name: entry.source_name.clone(),
                source_path: entry.source_path.clone(),
                table: Arc::clone(&entry.table),
                adjusted: Some(Arc::clone(new)),
                output: entry.output.clone(),
            });
        }
    }
}

fn changed_result(adjusted: ColumnSelectionData, applied: String, original: Arc<ColumnSelectionData>) -> NodeResult<FlowData> {
    NodeResult::ok(Some(FlowData::Changed(Arc::new(ChangedData {
        adjusted: Arc::new(adjusted),
        applied_formula: applied,
        original,
    }))))
}

/// `executeNumericAdjustmentNode`.
pub fn numeric_adjustment(call: &mut NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    let inputs = inputs_of(call.input);
    let mut selections: Vec<Arc<ColumnSelectionData>> = Vec::new();
    for (index, input) in inputs.iter().enumerate() {
        let Some(input) = input else { return NodeResult::failure(format!("Invalid input at index {index}: No data provided")) };
        match input {
            FlowData::Columns(data) => selections.push(Arc::clone(data)),
            FlowData::Changed(changed) => selections.push(Arc::clone(&changed.adjusted)),
            _ => {
                return NodeResult::failure(format!("Invalid input at index {index}: Expected ColumnSelection or ChangedColumnSelection data"))
            }
        }
    }
    let merged: Arc<ColumnSelectionData> = if selections.len() == 1 {
        Arc::clone(&selections[0])
    } else {
        struct Slot {
            column: ColumnTable,
            selected: Vec<String>,
            data: Vec<(String, String)>,
        }
        let mut slots: Vec<(String, Slot)> = Vec::new();
        let mut sources: Vec<Arc<TableEntry>> = Vec::new();
        for selection in &selections {
            for column in &selection.columns {
                let key = format!("{}|{}", column.table_name, column.file_name);
                match slots.iter_mut().find(|(existing, _)| *existing == key) {
                    None => {
                        let mut data: Vec<(String, String)> = Vec::new();
                        // `new Map(column.data.map(d => [d.col, d]))`: the last entry of a column name wins, at its first place.
                        for (col, value) in &column.data {
                            match data.iter_mut().find(|(existing, _)| existing == col) {
                                Some(slot) => slot.1 = value.clone(),
                                None => data.push((col.clone(), value.clone())),
                            }
                        }
                        let mut selected: Vec<String> = Vec::new();
                        for name in &column.selected_columns {
                            if !selected.contains(name) {
                                selected.push(name.clone());
                            }
                        }
                        slots.push((key, Slot { column: column.clone(), selected, data }));
                    }
                    Some((_, slot)) => {
                        for name in &column.selected_columns {
                            if !slot.selected.contains(name) {
                                slot.selected.push(name.clone());
                            }
                        }
                        for (col, value) in &column.data {
                            if !slot.data.iter().any(|(existing, _)| existing == col) {
                                slot.data.push((col.clone(), value.clone()));
                            }
                        }
                    }
                }
            }
            for entry in &selection.source_tables {
                if !sources.iter().any(|seen| seen.name == entry.name && seen.file_name == entry.file_name) {
                    sources.push(Arc::clone(entry));
                }
            }
        }
        let columns: Vec<ColumnTable> = slots
            .into_iter()
            .map(|(_, slot)| ColumnTable { selected_columns: slot.selected, data: slot.data, ..slot.column })
            .collect();
        let count = columns.iter().map(|column| column.selected_columns.len()).sum();
        Arc::new(ColumnSelectionData { columns, source_tables: sources, selected_column_count: count })
    };
    let formula = js_trim(call.text_value).to_string();
    if formula.is_empty() {
        return NodeResult::failure("No value provided. Enter a number or a mathematical expression using x as the input variable.");
    }
    if let Err(message) = evaluate_formula(&formula, 1.0) {
        return NodeResult::failure(format!("Invalid formula: {message}"));
    }
    let mut adjusted = (*merged).clone();
    let applied = formula.clone();
    apply_to_columns(call.scope, &mut adjusted, &|number| evaluate_formula(&formula, number).ok());
    changed_result(adjusted, applied, merged)
}

/// The changed inputs of Math Max / Math Ceil / Merge Changes, each validated.
fn changed_inputs(input: &InputData<FlowData>) -> Result<Vec<Arc<ChangedData>>, String> {
    let mut out = Vec::new();
    for (index, item) in inputs_of(input).into_iter().enumerate() {
        match item {
            Some(FlowData::Changed(changed)) => out.push(Arc::clone(changed)),
            _ => return Err(format!("Invalid input at index {index}: Expected ChangedColumnSelection data")),
        }
    }
    Ok(out)
}

fn key_of_row(table: &crate::changed::AdjTable, row: &[AdjCell], names: &[String]) -> String {
    Json::Arr(
        names
            .iter()
            .map(|name| {
                let value = row.iter().enumerate().find(|(index, cell)| table.cell_name(*index, cell) == name).map(|(_, cell)| Json::Str(table.resolved(cell)));
                Json::Arr(vec![Json::Str(name.clone()), value.unwrap_or(Json::Null)])
            })
            .collect(),
    )
    .to_json_string()
}

/// `mergeChangedColumnRows`: puts the selected cells of `current`'s rows into `existing`'s.
fn merge_changed_rows(scope: &mut TaintScope, existing: &mut ColumnTable, current: &ColumnTable) {
    let (existing_base, current_base) = (existing.source_table.base().clone(), current.source_table.base().clone());
    if !(existing_base.table_schema.is_some() && existing_base.rows.is_some() && current_base.table_schema.is_some() && current_base.rows.is_some()) {
        return;
    }
    note_partial(scope, current);
    note_partial(scope, existing);
    let current_table = current.source_table.to_adjustable();
    let mut existing_table = existing.source_table.to_adjustable();
    let current_selected: HashSet<&str> = current.selected_columns.iter().map(String::as_str).collect();
    // `getMergeIdentityColumnNames`
    let fields = &current_base.table_schema.as_ref().expect("checked").parsed.fields;
    let key_names: Vec<String> = fields.iter().filter(|field| field.is_key).map(|field| field.name.clone()).collect();
    let identity: Vec<String> = if !key_names.is_empty() {
        key_names
    } else {
        let changed: HashSet<&str> = existing.selected_columns.iter().chain(&current.selected_columns).map(String::as_str).collect();
        fields.iter().filter(|field| !changed.contains(field.name.as_str())).map(|field| field.name.clone()).collect()
    };
    let replace_selected = |target: &mut Vec<AdjCell>, source: &[AdjCell], target_table: &crate::changed::AdjTable| {
        for (index, cell) in source.iter().enumerate() {
            if !current_selected.contains(current_table.cell_name(index, cell)) {
                continue;
            }
            let name = current_table.cell_name(index, cell);
            if let Some(at) = (0..target.len()).find(|&at| target_table.cell_name(at, &target[at]) == name) {
                target[at] = cell.clone();
            }
        }
    };
    if identity.is_empty() {
        for (row_index, row) in current_table.rows.iter().enumerate() {
            if row_index >= existing_table.rows.len() {
                existing_table.rows.push(row.clone());
                continue;
            }
            let snapshot = existing_table.clone();
            replace_selected(&mut existing_table.rows[row_index], row, &snapshot);
        }
    } else {
        let mut by_identity: HashMap<String, usize> = HashMap::new();
        for (index, row) in existing_table.rows.iter().enumerate() {
            by_identity.insert(key_of_row(&existing_table, row, &identity), index);
        }
        for row in &current_table.rows {
            let key = key_of_row(&current_table, row, &identity);
            match by_identity.get(&key).copied() {
                None => {
                    existing_table.rows.push(row.clone());
                    by_identity.insert(key, existing_table.rows.len() - 1);
                }
                Some(at) => {
                    let snapshot = existing_table.clone();
                    replace_selected(&mut existing_table.rows[at], row, &snapshot);
                }
            }
        }
    }
    existing.source_table = SourceTable::Adjusted(Arc::new(existing_table));
}

/// The table, selected-columns and data merge of one more input into the first (shared by the three merge sites).
fn merge_into(scope: &mut TaintScope, merged: &mut ColumnSelectionData, current: &ColumnSelectionData, merge_sources: bool) {
    for current_column in &current.columns {
        let found = merged.columns.iter().position(|col| col.table_name == current_column.table_name && col.file_name == current_column.file_name);
        match found {
            Some(at) => {
                let existing = &mut merged.columns[at];
                let old = existing.source_table.clone();
                merge_changed_rows(scope, existing, current_column);
                if let SourceTable::Adjusted(new) = existing.source_table.clone() {
                    rebind(&mut merged.source_tables, &old, &new);
                }
                let existing = &mut merged.columns[at];
                for name in &current_column.selected_columns {
                    if !existing.selected_columns.contains(name) {
                        existing.selected_columns.push(name.clone());
                    }
                }
                // `new Map(existing.data.map(d => [d.col, d]))`, built once: a repeated name maps to its last entry.
                let mut known: HashMap<String, usize> = HashMap::new();
                for (index, (col, _)) in existing.data.iter().enumerate() {
                    known.insert(col.clone(), index);
                }
                for (col, value) in &current_column.data {
                    match known.get(col) {
                        Some(&index) => existing.data[index].1 = value.clone(),
                        None => existing.data.push((col.clone(), value.clone())),
                    }
                }
            }
            None => merged.columns.push(current_column.clone()),
        }
    }
    if merge_sources {
        for entry in &current.source_tables {
            if !merged.source_tables.iter().any(|seen| seen.name == entry.name && seen.file_name == entry.file_name) {
                merged.source_tables.push(Arc::clone(entry));
            }
        }
        merged.selected_column_count += current.selected_column_count;
    }
}

/// The merged input of Math Max / Math Ceil: the single input as it is, or the first cloned and merged with the rest.
fn merged_changed(scope: &mut TaintScope, inputs: &[Arc<ChangedData>]) -> (Arc<ColumnSelectionData>, Arc<ColumnSelectionData>) {
    if inputs.len() == 1 {
        return (Arc::clone(&inputs[0].adjusted), Arc::clone(&inputs[0].original));
    }
    let mut merged = (*inputs[0].adjusted).clone();
    for input in &inputs[1..] {
        merge_into(scope, &mut merged, &input.adjusted, true);
    }
    (Arc::new(merged), Arc::clone(&inputs[0].original))
}

/// `Math.max(a, b)` for two non-NaN numbers: `max(-0, 0)` is `0`.
fn js_max(a: f64, b: f64) -> f64 {
    if a == b && a == 0.0 {
        return if a.is_sign_negative() { b } else { a };
    }
    a.max(b)
}

/// `executeMathMaxNode`.
pub fn math_max(call: &mut NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    let inputs = match changed_inputs(call.input) {
        Ok(inputs) => inputs,
        Err(message) => return NodeResult::failure(message),
    };
    let (merged, original) = merged_changed(call.scope, &inputs);
    let max_value = parse_float(js_trim(call.text_value));
    if max_value.is_nan() {
        return NodeResult::failure("Invalid value. Please enter a valid number.");
    }
    let mut adjusted = (*merged).clone();
    apply_to_columns(call.scope, &mut adjusted, &|number| Some(js_max(number, max_value)));
    changed_result(adjusted, format!("Math.max(x, {})", number_to_string(max_value)), original)
}

/// `executeMathCeilNode`.
pub fn math_ceil(call: &mut NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    let inputs = match changed_inputs(call.input) {
        Ok(inputs) => inputs,
        Err(message) => return NodeResult::failure(message),
    };
    let (merged, original) = merged_changed(call.scope, &inputs);
    let mut adjusted = (*merged).clone();
    apply_to_columns(call.scope, &mut adjusted, &|number| Some(number.ceil()));
    changed_result(adjusted, "Math.ceil(x)".into(), original)
}

/// `executeMergeChangesNode`.
pub fn merge_changes(call: &mut NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    let inputs = match changed_inputs(call.input) {
        Ok(inputs) => inputs,
        Err(message) => return NodeResult::failure(message),
    };
    let mut merged = (*inputs[0].adjusted).clone();
    for input in &inputs[1..] {
        merge_into(call.scope, &mut merged, &input.adjusted, false);
    }
    changed_result(merged, format!("Merged {} inputs", inputs.len()), Arc::clone(&inputs[0].original))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FlowPayload;
    use crate::tables::{PackedTable, SchemaVersion, TableEntry};
    use crate::taint::{InputTaint, TaintScope};
    use whmm_core::db::{Cell, CellValue, DbVersion};
    use crate::tables::RowCell;

    fn schema() -> Arc<SchemaVersion> {
        let json = Json::parse(
            r#"{"version":1,"fields":[{"name":"key","field_type":"StringU8","is_key":true,"is_reference":null},{"name":"hp","field_type":"I32","is_key":false,"is_reference":null}]}"#,
        )
        .unwrap();
        let parsed = DbVersion::from_json(&json.to_json_string()).unwrap();
        Arc::new(SchemaVersion { json, parsed })
    }

    fn table(rows: &[(&str, i32)]) -> Arc<TableEntry> {
        let cells = rows
            .iter()
            .map(|(key, hp)| {
                vec![
                    RowCell::Typed(Cell { field_index: 0, range: 0..0, value: CellValue::StringU8((*key).into()) }),
                    RowCell::Typed(Cell { field_index: 1, range: 0..0, value: CellValue::I32(*hp) }),
                ]
            })
            .collect();
        Arc::new(TableEntry {
            name: "db\\units_tables".into(),
            file_name: "db\\units_tables\\data__".into(),
            source_name: "m.pack".into(),
            source_path: "M\\m.pack".into(),
            adjusted: None,
            output: None,
            table: Arc::new(PackedTable {
                name: "db\\units_tables\\data__".into(),
                file_size: 1,
                start_pos: 0,
                is_compressed: false,
                guid: None,
                version: Some(1),
                db_preamble: None,
                read_only: false,
                parse_error: None,
                table_schema: Some(schema()),
                rows: Some(cells),
                tail: Vec::new(),
            hand_built: false,
                payload: None,
                raw: None,
                entry_count: None,
            }),
        })
    }

    fn selection(entry: &Arc<TableEntry>, columns: &[&str]) -> FlowData {
        FlowData::Columns(Arc::new(ColumnSelectionData {
            columns: vec![ColumnTable {
                table_name: entry.name.clone(),
                file_name: entry.file_name.clone(),
                source_name: entry.source_name.clone(),
                source_path: entry.source_path.clone(),
                source_table: SourceTable::Plain(Arc::clone(&entry.table)),
                selected_columns: columns.iter().map(|c| c.to_string()).collect(),
                data: vec![("hp".into(), "7".into())],
            }],
            source_tables: vec![Arc::clone(entry)],
            selected_column_count: columns.len(),
        }))
    }

    fn run(
        node: fn(&mut NodeCall<'_, FlowData>) -> NodeResult<FlowData>,
        input: InputData<FlowData>,
        text: &str,
    ) -> NodeResult<FlowData> {
        let mut scope = TaintScope::new(InputTaint::default());
        let mut call = NodeCall { node_id: "n", node_type: "x", text_value: text, input: &input, config: None, scope: &mut scope };
        node(&mut call)
    }

    fn hp_values(result: &NodeResult<FlowData>) -> Vec<String> {
        let FlowData::Changed(changed) = result.data.as_ref().unwrap() else { panic!("expected a changed selection") };
        let table = changed.adjusted.columns[0].source_table.to_adjustable();
        table.rows.iter().map(|row| table.resolved(&row[1])).collect()
    }

    #[test]
    fn adjustment_rewrites_selected_cells_keeps_the_originals_and_the_shared_source_table() {
        let entry = table(&[("a", 100), ("b", -5)]);
        let result = run(numeric_adjustment, InputData::One(selection(&entry, &["hp"])), "x * 1.5");
        assert!(result.success, "{:?}", result.error);
        assert_eq!(hp_values(&result), ["150", "-7.5"]);
        let FlowData::Changed(changed) = result.data.as_ref().unwrap() else { unreachable!() };
        assert_eq!(changed.applied_formula, "x * 1.5");
        // The original is untouched; the adjusted `sourceTables` entry is the same object as the column's table.
        let original = changed.original.columns[0].source_table.to_adjustable();
        assert_eq!(original.resolved(&original.rows[0][1]), "100");
        let json = result.data.as_ref().unwrap().to_node_data_json();
        let source = json.get("adjustedInputData").unwrap().get("sourceTables").unwrap().as_arr().unwrap()[0].get("table").unwrap().get("schemaFields").unwrap().as_arr().unwrap()[1].clone();
        assert_eq!(source.get("resolvedKeyValue"), Some(&Json::Str("150".into())));
        assert_eq!(source.get("fields").unwrap().as_arr().unwrap()[0].get("val"), Some(&Json::Num(150.0)));
        assert_eq!(source.get("type"), Some(&Json::Str("I32".into())));
        // A text column holding digits is adjusted too (the node strips everything but digits, dots and minus).
        let text = run(numeric_adjustment, InputData::One(selection(&table(&[("wh_2", 1)]), &["key"])), "x + 1");
        let FlowData::Changed(changed) = text.data.as_ref().unwrap() else { unreachable!() };
        let adjusted = changed.adjusted.columns[0].source_table.to_adjustable();
        assert_eq!(adjusted.resolved(&adjusted.rows[0][0]), "3");
    }

    #[test]
    fn adjustment_errors() {
        let entry = table(&[("a", 1)]);
        assert_eq!(run(numeric_adjustment, InputData::Null, "x").error.as_deref(), Some("Invalid input at index 0: No data provided"));
        assert_eq!(
            run(numeric_adjustment, InputData::One(FlowData::Json(Json::Null)), "x").error.as_deref(),
            Some("Invalid input at index 0: Expected ColumnSelection or ChangedColumnSelection data")
        );
        assert_eq!(
            run(numeric_adjustment, InputData::One(selection(&entry, &["hp"])), "  ").error.as_deref(),
            Some("No value provided. Enter a number or a mathematical expression using x as the input variable.")
        );
        assert!(run(numeric_adjustment, InputData::One(selection(&entry, &["hp"])), "x +").error.unwrap().starts_with("Invalid formula: Formula evaluation failed: "));
        // A cell whose formula fails is kept as it was.
        let kept = run(numeric_adjustment, InputData::One(selection(&table(&[("a", -5)]), &["hp"])), "x ** 2");
        assert_eq!(hp_values(&kept), ["-5"]);
    }

    #[test]
    fn math_max_ceil_and_merge_chain_on_changed_selections() {
        let entry = table(&[("a", 1), ("b", 9)]);
        let first = run(numeric_adjustment, InputData::One(selection(&entry, &["hp"])), "x / 2");
        let changed = first.data.clone().unwrap();
        let max = run(math_max, InputData::List(vec![Some(changed.clone())]), "3");
        assert_eq!(hp_values(&max), ["3", "4.5"]);
        let FlowData::Changed(done) = max.data.as_ref().unwrap() else { unreachable!() };
        assert_eq!(done.applied_formula, "Math.max(x, 3)");
        assert_eq!(run(math_max, InputData::List(vec![Some(changed.clone())]), "nope").error.as_deref(), Some("Invalid value. Please enter a valid number."));
        let ceil = run(math_ceil, InputData::List(vec![Some(changed.clone())]), "");
        assert_eq!(hp_values(&ceil), ["1", "5"]);
        let doubled = run(numeric_adjustment, InputData::One(selection(&entry, &["hp"])), "x * 2").data.unwrap();
        let merged = run(merge_changes, InputData::List(vec![Some(changed), Some(doubled)]), "");
        // The later input replaces the selected cells of rows with the same key.
        assert_eq!(hp_values(&merged), ["2", "18"]);
        let FlowData::Changed(done) = merged.data.as_ref().unwrap() else { unreachable!() };
        assert_eq!(done.applied_formula, "Merged 2 inputs");
        assert_eq!(run(merge_changes, InputData::Null, "").error.as_deref(), Some("Invalid input at index 0: Expected ChangedColumnSelection data"));
    }

    #[test]
    fn merge_appends_rows_with_a_new_key() {
        let base = table(&[("a", 1)]);
        let extra = table(&[("a", 5), ("c", 7)]);
        let one = run(numeric_adjustment, InputData::One(selection(&base, &["hp"])), "x").data.unwrap();
        let two = run(numeric_adjustment, InputData::One(selection(&extra, &["hp"])), "x + 1").data.unwrap();
        let merged = run(merge_changes, InputData::List(vec![Some(one), Some(two)]), "");
        assert_eq!(hp_values(&merged), ["6", "8"]);
    }

    #[test]
    fn numeric_text_is_stripped_before_parsing() {
        assert_eq!(numeric_value("1,234.5 hp"), 1234.5);
        assert_eq!(numeric_value("wh_inf_2"), 2.0);
        assert!(numeric_value("abc").is_nan());
        assert_eq!(numeric_value("-5"), -5.0);
        // `1-2` keeps its minus: parseFloat stops there.
        assert_eq!(numeric_value("1-2"), 1.0);
        assert!(numeric_value("-").is_nan());
    }

    #[test]
    fn math_max_follows_js_zero_signs() {
        assert!(js_max(-0.0, 0.0).is_sign_positive());
        assert!(js_max(0.0, -0.0).is_sign_positive());
        assert!(js_max(-0.0, -0.0).is_sign_negative());
        assert_eq!(js_max(3.0, 5.0), 5.0);
    }
}
