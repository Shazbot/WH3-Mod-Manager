//! Table and column selection: `tableselection`, `tableselectiondropdown`, `columnselection`,
//! `columnselectiondropdown` and `groupbycolumns` (`nodeExecutor.ts` `executeTableSelectionNode` and neighbours).
use std::collections::HashMap;
use std::sync::Arc;

use crate::context::FlowContext;
use crate::changed::SourceTable;
use crate::data::{ColumnSelectionData, ColumnTable, FlowData, TableSelectionData};
use crate::executor::NodeCall;
use crate::js_coerce::js_trim;
use crate::json::{obj, Json};
use crate::model::{InputData, NodeResult};
use crate::nodes::{config_field, config_string, get_node_config};
use crate::tables::{
    get_table_files_for_pack_and_tables, narrow_files_to_packs_with_tables, narrow_table_selection_taint, partial_source, resolve_effective_table_rows,
    EffectiveRowProvenance, PackedTable, TableEntry,
};
use crate::taint::TaintScope;

fn pack_files(input: &InputData<FlowData>) -> Option<&Json> {
    input.one().and_then(FlowData::as_json).filter(|data| data.get("type").and_then(Json::as_str) == Some("PackFiles"))
}

fn table_selection(input: &InputData<FlowData>) -> Option<&Arc<TableSelectionData>> {
    match input.one() {
        Some(FlowData::Tables(data)) => Some(data),
        _ => None,
    }
}

/// The shared body of both table inputs: every loaded pack's matching tables, resolved to effective rows.
pub(crate) fn select_tables(
    ctx: &mut FlowContext,
    scope: &mut TaintScope,
    files: &Json,
    table_names: &[String],
) -> NodeResult<FlowData> {
    let mut selected: Vec<Arc<TableEntry>> = Vec::new();
    let all_files = files.get("files").and_then(Json::as_arr).cloned().unwrap_or_default();
    let list = narrow_files_to_packs_with_tables(ctx, &all_files, table_names);
    for file in &list {
        if !file.get("loaded").is_some_and(Json::is_truthy) {
            continue;
        }
        let Some(path) = file.get("path").and_then(Json::as_str) else { continue };
        // An unreadable pack is logged and skipped.
        let Ok((source_name, source_path, matching)) = get_table_files_for_pack_and_tables(ctx, scope, path, table_names) else { continue };
        for (table_name, tables) in table_names.iter().zip(&matching) {
            for table in tables {
                selected.push(Arc::new(TableEntry {
                    name: table_name.clone(),
                    file_name: table.name.clone(),
                    source_name: source_name.clone(),
                    source_path: source_path.clone(),
                    table: Arc::clone(table),
                    adjusted: None,
                    output: None,
                }));
            }
        }
    }
    let mut provenance = EffectiveRowProvenance::default();
    let effective = resolve_effective_table_rows(&selected, &mut provenance);
    narrow_table_selection_taint(scope, &provenance);
    NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData {
        tables: effective,
        source_files: files.get("files").and_then(Json::as_arr).cloned().unwrap_or_default(),
    }))))
}

pub(crate) fn db_name(name: &str) -> String {
    if name.starts_with("db\\") {
        name.to_string()
    } else {
        format!("db\\{name}")
    }
}

/// `executeTableSelectionNode`.
pub fn table_selection_node(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    let Some(files) = pack_files(call.input).cloned() else { return NodeResult::failure("Invalid input: Expected PackFiles data") };
    let names: Vec<String> =
        call.text_value.split('\n').filter(|line| !js_trim(line).is_empty()).map(|line| db_name(js_trim(line))).collect();
    select_tables(ctx, call.scope, &files, &names)
}

/// `executeTableSelectionDropdownNode`.
pub fn table_selection_dropdown_node(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    let parsed = get_node_config(call.config, call.text_value);
    let selected = config_string(&parsed, "selectedTable").unwrap_or_else(|| call.text_value.to_string());
    let Some(files) = pack_files(call.input).cloned() else { return NodeResult::failure("Invalid input: Expected PackFiles data") };
    if js_trim(&selected).is_empty() {
        return NodeResult::failure("No table selected. Please select a table from the dropdown.");
    }
    select_tables(ctx, call.scope, &files, &[db_name(&selected)])
}

/// `getRowsForPackedFile` without a rows cache: records the partial file, then the rows of an amended table.
pub(crate) fn rows_of<'a>(scope: &mut TaintScope, table: &'a PackedTable) -> &'a [Vec<crate::tables::RowCell>] {
    if table.is_partial() {
        scope.record_partial_file(partial_source(table, None));
    }
    match (&table.table_schema, &table.rows) {
        (Some(_), Some(rows)) => rows,
        _ => &[],
    }
}

fn column_selection(
    call: &mut NodeCall<'_, FlowData>,
    selected_columns: Vec<String>,
) -> NodeResult<FlowData> {
    let Some(input) = table_selection(call.input).cloned() else {
        return NodeResult::failure("Invalid input: Expected TableSelection data");
    };
    let selected_set: std::collections::HashSet<&str> = selected_columns.iter().map(String::as_str).collect();
    let mut columns = Vec::new();
    for entry in &input.tables {
        let table = &entry.table;
        if table.table_schema.is_some() && table.rows.as_ref().is_some_and(|rows| !rows.is_empty()) {
            let mut data = Vec::new();
            for row in rows_of(call.scope, table) {
                for (index, cell) in row.iter().enumerate() {
                    let name = table.cell_name(index, cell);
                    if selected_set.contains(name) {
                        data.push((name.to_string(), table.resolved(cell)));
                    }
                }
            }
            columns.push(ColumnTable {
                table_name: entry.name.clone(),
                file_name: entry.file_name.clone(),
                source_name: entry.source_name.clone(),
                source_path: entry.source_path.clone(),
                source_table: SourceTable::Plain(Arc::clone(table)),
                selected_columns: selected_columns.clone(),
                data,
            });
        }
    }
    let selected_column_count = columns.iter().map(|column| column.selected_columns.len()).sum();
    NodeResult::ok(Some(FlowData::Columns(Arc::new(ColumnSelectionData { columns, source_tables: input.tables.clone(), selected_column_count }))))
}

/// `executeColumnSelectionNode`.
pub fn column_selection_node(call: &mut NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    if table_selection(call.input).is_none() {
        return NodeResult::failure("Invalid input: Expected TableSelection data");
    }
    let columns = call.text_value.split('\n').filter(|line| !js_trim(line).is_empty()).map(|line| js_trim(line).to_string()).collect();
    column_selection(call, columns)
}

/// `executeColumnSelectionDropdownNode`.
pub fn column_selection_dropdown_node(call: &mut NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    let parsed = get_node_config(call.config, call.text_value);
    let selected = config_string(&parsed, "selectedColumn").unwrap_or_else(|| call.text_value.to_string());
    // The log line reads `inputData.tables.length` before the type check, so a missing input throws.
    match call.input {
        InputData::Null => return NodeResult::failure("Cannot read properties of null (reading 'tables')"),
        InputData::One(FlowData::Tables(_)) => {}
        InputData::One(FlowData::Json(json)) if json.get("tables").is_some_and(|tables| tables.as_arr().is_some()) => {}
        _ => return NodeResult::failure("Cannot read properties of undefined (reading 'length')"),
    }
    if table_selection(call.input).is_none() {
        return NodeResult::failure("Invalid input: Expected TableSelection data");
    }
    if js_trim(&selected).is_empty() {
        return NodeResult::failure("No column selected. Please select a column from the dropdown.");
    }
    column_selection(call, vec![js_trim(&selected).to_string()])
}

/// `executeGroupByColumnsNode`.
pub fn group_by_columns_node(call: &mut NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    let Some(input) = table_selection(call.input).cloned() else {
        return NodeResult::failure("Invalid input: Expected TableSelection data");
    };
    let parsed = get_node_config(call.config, call.text_value);
    if !parsed.as_ref().is_some_and(Json::is_truthy) {
        return NodeResult::failure("Invalid column configuration. Expected JSON with column1 and column2 fields.");
    }
    let truthy_text = |key: &str| config_field(&parsed, key).filter(|value| value.is_truthy()).map(Json::to_js_string).unwrap_or_default();
    let (column1, column2) = (truthy_text("column1"), truthy_text("column2"));
    let only_for_multiple = config_field(&parsed, "onlyForMultiple").is_some_and(Json::is_truthy);
    if js_trim(&column1).is_empty() || js_trim(&column2).is_empty() {
        return NodeResult::failure(format!("Both column1 and column2 must be selected. Received: column1=\"{column1}\", column2=\"{column2}\""));
    }
    let mut order: Vec<(String, Vec<String>)> = Vec::new();
    let mut index_of: HashMap<String, usize> = HashMap::new();
    for entry in &input.tables {
        let table = &entry.table;
        if table.table_schema.is_none() || !table.rows.as_ref().is_some_and(|rows| !rows.is_empty()) {
            continue;
        }
        let rows = rows_of(call.scope, table);
        let (Some(first), Some(second)) = (table.column_index(&column1), table.column_index(&column2)) else { continue };
        for row in rows {
            if row.len() > first && row.len() > second {
                let (key, value) = (table.resolved(&row[first]), table.resolved(&row[second]));
                let slot = *index_of.entry(key.clone()).or_insert_with(|| {
                    order.push((key, Vec::new()));
                    order.len() - 1
                });
                order[slot].1.push(value);
            }
        }
    }
    if only_for_multiple {
        order.retain(|(_, values)| values.len() > 1);
    }
    let text: Vec<Json> = order.iter().map(|(key, _)| Json::Str(key.clone())).collect();
    let lines: Vec<Json> = order.iter().map(|(_, values)| Json::Arr(values.iter().cloned().map(Json::Str).collect())).collect();
    let count = order.len();
    NodeResult::ok(Some(FlowData::Json(obj([
        ("type", "GroupedText".into()),
        ("text", Json::Arr(text)),
        ("textLines", Json::Arr(lines)),
        ("groupCount", count.into()),
    ]))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FlowPayload;
    use crate::taint::{InputTaint, TaintScope};

    fn run(
        node: fn(&mut NodeCall<'_, FlowData>) -> NodeResult<FlowData>,
        input: InputData<FlowData>,
        config: Option<&str>,
        text: &str,
    ) -> NodeResult<FlowData> {
        let mut scope = TaintScope::new(InputTaint::default());
        let config = config.map(|text| Json::parse(text).unwrap());
        let mut call = NodeCall { node_id: "n", node_type: "x", text_value: text, input: &input, config: config.as_ref(), scope: &mut scope };
        node(&mut call)
    }

    fn empty_tables() -> InputData<FlowData> {
        InputData::One(FlowData::Tables(Arc::new(TableSelectionData { tables: vec![], source_files: vec![] })))
    }

    #[test]
    fn column_selection_checks_its_input_and_counts_selected_columns_per_table() {
        let invalid = "Invalid input: Expected TableSelection data";
        assert_eq!(run(column_selection_node, InputData::Null, None, "a").error.as_deref(), Some(invalid));
        let ok = run(column_selection_node, empty_tables(), None, "a\n b \n\n");
        let FlowData::Columns(data) = ok.data.unwrap() else { panic!("expected columns") };
        assert_eq!((data.columns.len(), data.selected_column_count), (0, 0));
    }

    #[test]
    fn column_dropdown_reads_tables_of_a_missing_input_like_the_typescript_log_line_does() {
        assert_eq!(run(column_selection_dropdown_node, InputData::Null, None, "a").error.as_deref(), Some("Cannot read properties of null (reading 'tables')"));
        let packs = InputData::One(FlowData::Json(Json::parse(r#"{"type":"PackFiles","files":[]}"#).unwrap()));
        assert_eq!(
            run(column_selection_dropdown_node, packs, None, "a").error.as_deref(),
            Some("Cannot read properties of undefined (reading 'length')")
        );
        assert_eq!(
            run(column_selection_dropdown_node, empty_tables(), Some(r#"{"selectedColumn":"  "}"#), "").error.as_deref(),
            Some("No column selected. Please select a column from the dropdown.")
        );
        assert!(run(column_selection_dropdown_node, empty_tables(), Some(r#"{"selectedColumn":"a"}"#), "").success);
    }

    #[test]
    fn group_by_columns_validates_its_config() {
        assert_eq!(
            run(group_by_columns_node, empty_tables(), None, "").error.as_deref(),
            Some("Invalid column configuration. Expected JSON with column1 and column2 fields.")
        );
        assert_eq!(
            run(group_by_columns_node, empty_tables(), Some(r#"{"column1":"a","column2":" "}"#), "").error.as_deref(),
            Some("Both column1 and column2 must be selected. Received: column1=\"a\", column2=\" \"")
        );
        let grouped = run(group_by_columns_node, empty_tables(), Some(r#"{"column1":"a","column2":"b"}"#), "");
        assert_eq!(grouped.data.unwrap().to_node_data_json().to_json_string(), r#"{"type":"GroupedText","text":[],"textLines":[],"groupCount":0}"#);
        assert_eq!(run(group_by_columns_node, InputData::Null, None, "").error.as_deref(), Some("Invalid input: Expected TableSelection data"));
    }
}
