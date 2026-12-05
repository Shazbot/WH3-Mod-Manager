//! Tables made from nothing or from text: `customschema`, `customrowsinput`, `readtsvfrompack`, and the loc editor
//! `editloctext` (`executeCustomSchemaNode`, `executeCustomRowsInputNode`, `executeReadTSVFromPackNode`,
//! `executeEditLocTextNode`, `src/nodeExecutor.ts`).
//!
//! The tables Custom Rows Input and Read TSV make are hand-built (`PackedTable::hand_built`): every cell is a `String`
//! field whatever the column type says, the schema is version 1 with the first column as the key, and the entry has no
//! source pack (Custom Rows) or the pack the TSV came from. Saved, such a column is written as its string bytes, as
//! TypeScript writes it. **B11 (replicated):** Read TSV splits on `\n` only, so a CRLF file leaves `\r` on the last
//! cell of every line, and the file name matches by suffix, case-insensitively (`foo.tsv` finds `xfoo.tsv`) - but the
//! bytes of a pack entry are only read for the exact name TypeScript asked for, so a suffix match that is not that
//! exact entry is skipped over to the next pack, as the TypeScript does.
use std::sync::Arc;

use whmm_core::js::lower;

use crate::context::FlowContext;
use crate::data::{FlowData, TableSelectionData};
use crate::executor::NodeCall;
use crate::js_coerce::js_trim;
use crate::json::{obj, Json, JsonObject};
use crate::model::{InputData, NodeResult};
use crate::nodes::tableops::schema_with;
use crate::nodes::tables::rows_of;
use crate::nodes::{config_field, get_node_config};
use crate::tables::{pack_index, PackedTable, RowCell, SynthCell, TableEntry};
use crate::taint::{select_entries, DataTaint, ResultTaint};
use crate::type_to_buffer::type_to_buffer;

type Outcome = Result<NodeResult<FlowData>, String>;

fn text(value: &str) -> Json {
    Json::Str(value.to_string())
}

fn empty_selection() -> NodeResult<FlowData> {
    NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData { tables: Vec::new(), source_files: Vec::new() }))))
}

/// `x || ""` of a config or row value: the value itself when truthy.
fn or_empty(value: Option<&Json>) -> Json {
    match value {
        Some(value) if value.is_truthy() => value.clone(),
        _ => text(""),
    }
}

fn schema_columns(input: &Json) -> Vec<Json> {
    match input.get("schemaColumns") {
        Some(Json::Arr(columns)) => columns.clone(),
        _ => Vec::new(),
    }
}

fn column_name(column: &Json) -> String {
    column.get("name").map(Json::to_js_string).unwrap_or_default()
}

/// The schema both table makers build: version 1, the first column the key.
fn built_schema(columns: &[Json], description: &str) -> Option<Arc<crate::tables::SchemaVersion>> {
    let fields = columns
        .iter()
        .enumerate()
        .map(|(index, column)| {
            let name = column_name(column);
            let mut field = JsonObject::new();
            field.insert("name", text(&name));
            if let Some(field_type) = column.get("type") {
                field.insert("field_type", field_type.clone());
            }
            field.insert("is_key", Json::Bool(index == 0));
            field.insert("default_value", text(""));
            field.insert("is_filename", Json::Bool(false));
            field.insert("is_reference", Json::Arr(Vec::new()));
            field.insert("description", text(&format!("{description} {name}")));
            field.insert("ca_order", Json::Num(index as f64));
            field.insert("is_bitwise", Json::Num(0.0));
            field.insert("enum_values", Json::Obj(JsonObject::new()));
            Json::Obj(field)
        })
        .collect();
    schema_with(Json::Num(1.0), fields)
}

/// `executeCustomSchemaNode`.
pub fn custom_schema(call: &NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    let Some(parsed) = get_node_config(call.config, call.text_value).filter(Json::is_truthy) else {
        return NodeResult::failure("Invalid configuration: Failed to parse node settings");
    };
    let columns = match parsed.get("schemaColumns") {
        Some(value) if value.is_truthy() => value.clone(),
        _ => Json::Arr(Vec::new()),
    };
    NodeResult::ok(Some(FlowData::Json(obj([("type", text("CustomSchema")), ("schemaColumns", columns)]))))
}

fn is_custom_schema(data: Option<&FlowData>) -> Option<&Json> {
    data.and_then(FlowData::as_json).filter(|json| json.get("type").and_then(Json::as_str) == Some("CustomSchema"))
}

/// `executeCustomRowsInputNode`.
pub fn custom_rows_input(call: &NodeCall<'_, FlowData>) -> Outcome {
    let Some(schema) = is_custom_schema(call.input.one()) else { return Ok(NodeResult::failure("Invalid input: Expected CustomSchema data")) };
    let Some(parsed) = get_node_config(call.config, call.text_value).filter(Json::is_truthy) else {
        return Ok(NodeResult::failure("Invalid configuration: Failed to parse node settings"));
    };
    let parsed = Some(parsed);
    let rows: Vec<Json> = match config_field(&parsed, "customRows") {
        Some(Json::Arr(rows)) => rows.clone(),
        Some(value) if value.is_truthy() => return Err("customRows is not iterable".into()),
        _ => Vec::new(),
    };
    let table_name = config_field(&parsed, "tableName").filter(|value| value.is_truthy()).map(Json::to_js_string).unwrap_or_default();
    let columns = schema_columns(schema);
    if columns.is_empty() || rows.is_empty() {
        return Ok(empty_selection());
    }
    let trimmed = js_trim(&table_name);
    let resolved = if trimmed.is_empty() { format!("_custom_{}", call.node_id) } else { trimmed.to_string() };
    let packed_name = if resolved.starts_with("db\\") { resolved } else { format!("db\\{resolved}") };
    let schema = built_schema(&columns, "Custom column");
    let mut cells: Vec<SynthCell> = Vec::new();
    for row in &rows {
        for column in &columns {
            let value = or_empty(row.get(&column_name(column)));
            let mut cell = JsonObject::new();
            cell.insert("name", text(&column_name(column)));
            cell.insert("resolvedKeyValue", value.clone());
            if let Some(column_type) = column.get("type") {
                cell.insert("type", column_type.clone());
            }
            cell.insert("fields", Json::Arr(vec![obj([("type", text("String")), ("val", value)])]));
            cells.push(SynthCell(Json::Obj(cell)));
        }
    }
    let table = PackedTable::hand_built(packed_name.clone(), schema, cells);
    let entry = TableEntry {
        name: packed_name.clone(),
        file_name: packed_name,
        source_name: String::new(),
        source_path: String::new(),
        table: Arc::new(table),
        adjusted: None,
        output: None,
    };
    Ok(NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData { tables: vec![Arc::new(entry)], source_files: Vec::new() })))))
}

/// `.replace(/\.tsv$/i, "")`.
fn without_tsv(name: &str) -> &str {
    if name.len() >= 4 && name.is_char_boundary(name.len() - 4) && name[name.len() - 4..].eq_ignore_ascii_case(".tsv") {
        &name[..name.len() - 4]
    } else {
        name
    }
}

/// `executeReadTSVFromPackNode`.
pub fn read_tsv_from_pack(ctx: &mut FlowContext, call: &NodeCall<'_, FlowData>) -> Outcome {
    let (schema_data, packs_data) = match call.input {
        InputData::List(items) => (items.first().and_then(Option::as_ref), items.get(1).and_then(Option::as_ref)),
        InputData::One(data) => (Some(data), None),
        _ => (None, None),
    };
    let Some(schema) = is_custom_schema(schema_data) else { return Ok(NodeResult::failure("Invalid input: Expected CustomSchema data")) };
    let columns = schema_columns(schema);
    let Some(parsed) = get_node_config(call.config, call.text_value).filter(Json::is_truthy) else {
        return Ok(NodeResult::failure("Invalid configuration: Failed to parse node settings"));
    };
    let parsed = Some(parsed);
    let tsv_file_name = config_field(&parsed, "tsvFileName").filter(|value| value.is_truthy()).map(Json::to_js_string).unwrap_or_default();
    if tsv_file_name.is_empty() || columns.is_empty() {
        return Ok(empty_selection());
    }
    let packs: Vec<String> = match packs_data.and_then(FlowData::as_json).filter(|json| json.get("type").and_then(Json::as_str) == Some("PackFiles")) {
        Some(pack_files) => pack_files
            .get("files")
            .and_then(Json::as_arr)
            .map(|files| files.iter().filter_map(|file| file.get("path").filter(|path| path.is_truthy()).map(Json::to_js_string)).collect())
            .unwrap_or_default(),
        None => ctx.env.app_data.enabled_mods.iter().map(|module| module.path.clone()).collect(),
    };
    let tsv_file_name = tsv_file_name.replace('/', "\\");
    let wanted = lower(&tsv_file_name);
    let mut found: Option<(String, String, String)> = None;
    for pack_path in &packs {
        let Ok(index) = pack_index(ctx, pack_path) else { continue };
        // The first file (sorted by name) whose name ends with the wanted one; its bytes exist only when it is the exact
        // entry asked for.
        let Some(file) = index.files.iter().find(|file| lower(&file.name).ends_with(&wanted)) else { continue };
        if file.name != tsv_file_name {
            continue;
        }
        let Ok(bytes) = index.payload_of(&file.name) else { continue };
        found = Some((String::from_utf8_lossy(&bytes).into_owned(), index.name.clone(), index.path.clone()));
        break;
    }
    let Some((content, pack_name, pack_path)) = found.filter(|(content, _, _)| !content.is_empty()) else {
        return Ok(NodeResult::failure(format!("TSV file \"{tsv_file_name}\" not found in any enabled packs")));
    };
    let lines: Vec<&str> = content.split('\n').filter(|line| !js_trim(line).is_empty()).collect();
    if lines.len() <= 1 {
        return Ok(empty_selection());
    }
    let schema = built_schema(&columns, "Column")
        .map(|built| {
            // The description of a TSV column ends with the source.
            let mut json = built.json.clone();
            if let Some(Json::Arr(fields)) = json.as_obj_mut().and_then(|object| object.get_mut("fields")) {
                for field in fields.iter_mut() {
                    if let Json::Obj(object) = field {
                        let name = object.get("name").map(Json::to_js_string).unwrap_or_default();
                        object.insert("description", text(&format!("Column {name} from TSV")));
                    }
                }
            }
            crate::nodes::tableops::schema_of(json)
        })
        .unwrap_or(None);
    let mut cells: Vec<SynthCell> = Vec::new();
    for line in &lines[1..] {
        let values: Vec<&str> = line.split('\t').collect();
        for (index, column) in columns.iter().enumerate() {
            let value = values.get(index).copied().unwrap_or("");
            let mut cell = JsonObject::new();
            cell.insert("name", text(&column_name(column)));
            cell.insert("fields", Json::Arr(vec![obj([("type", text("String")), ("val", text(value))])]));
            if let Some(column_type) = column.get("type") {
                cell.insert("type", column_type.clone());
            }
            cell.insert("resolvedKeyValue", text(value));
            cells.push(SynthCell(Json::Obj(cell)));
        }
    }
    let stem = without_tsv(&tsv_file_name).to_string();
    let table = PackedTable::hand_built(format!("db\\_tsv_{stem}"), schema, cells);
    let entry = TableEntry {
        name: format!("_tsv_{stem}"),
        file_name: format!("db\\_tsv_{stem}"),
        source_name: pack_name,
        source_path: pack_path,
        table: Arc::new(table),
        adjusted: None,
        output: None,
    };
    Ok(NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData { tables: vec![Arc::new(entry)], source_files: Vec::new() })))))
}

/// `executeEditLocTextNode`.
pub fn edit_loc_text(call: &mut NodeCall<'_, FlowData>) -> Outcome {
    let Some(FlowData::Tables(input)) = call.input.one().cloned() else {
        return Ok(NodeResult::failure("Invalid input: Expected TableSelection data"));
    };
    let Some(parsed) = get_node_config(call.config, call.text_value).filter(Json::is_truthy) else {
        return Ok(NodeResult::failure("Invalid node configuration"));
    };
    let parsed = Some(parsed);
    let rules: Vec<Json> = match config_field(&parsed, "locRules") {
        Some(Json::Arr(rules)) => rules.iter().filter(|rule| rule.get("keyPrefix").is_some_and(Json::is_truthy)).cloned().collect(),
        _ => Vec::new(),
    };
    let input_taint = call.scope.current_single_input().cloned();
    if rules.is_empty() {
        call.scope.set_narrowed_output(ResultTaint::data(input_taint.unwrap_or_else(DataTaint::clean)), false);
        return Ok(NodeResult::ok(Some(FlowData::Tables(input))));
    }
    let mut tables: Vec<Arc<TableEntry>> = Vec::new();
    for entry in &input.tables {
        let table = &entry.table;
        let fields: Vec<String> = table
            .table_schema
            .as_ref()
            .map(|schema| schema.parsed.fields.iter().map(|field| field.name.clone()).collect())
            .unwrap_or_default();
        let (Some(key_index), Some(text_index)) = (fields.iter().position(|name| name == "key"), fields.iter().position(|name| name == "text")) else {
            tables.push(Arc::clone(entry));
            continue;
        };
        if table.rows.is_none() {
            tables.push(Arc::clone(entry));
            continue;
        }
        let text_type = table.table_schema.as_ref().map(|schema| schema.parsed.fields[text_index].field_type.name().to_string()).unwrap_or_default();
        let columns = table.columns();
        let rows = rows_of(call.scope, table);
        let mut updated: Vec<Vec<RowCell>> = Vec::with_capacity(rows.len());
        for row in rows {
            let resolved = |index: usize| row.get(index).map(|cell| table.resolved(cell));
            let loc_key = resolved(key_index).unwrap_or_default().to_lowercase();
            let original = resolved(text_index).unwrap_or_default();
            let mut next = original.clone();
            for rule in &rules {
                let prefix = rule.get("keyPrefix").map(Json::to_js_string).unwrap_or_default().to_lowercase();
                if !loc_key.starts_with(&prefix) {
                    continue;
                }
                if let Some(find) = rule.get("find").filter(|value| value.is_truthy()).map(Json::to_js_string) {
                    let replace = match rule.get("replaceWith") {
                        None | Some(Json::Null) => String::new(),
                        Some(value) => value.to_js_string(),
                    };
                    next = next.replace(&find, &replace);
                }
                if let Some(prepend) = rule.get("prepend").filter(|value| value.is_truthy()) {
                    next = format!("{}{next}", prepend.to_js_string());
                }
                if let Some(append) = rule.get("append").filter(|value| value.is_truthy()) {
                    next = format!("{next}{}", append.to_js_string());
                }
            }
            if next == original {
                updated.push(row.clone());
                continue;
            }
            let bytes = type_to_buffer(&text_type, &Json::Str(next.clone()))?;
            let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            let mut new_row = row.clone();
            if let Some(cell) = row.get(text_index) {
                let mut json = table.cell_synth(&columns, text_index, cell).0;
                if let Json::Obj(object) = &mut json {
                    object.insert("resolvedKeyValue", Json::Str(next));
                    object.insert("type", text("Buffer"));
                    object.insert("fields", Json::Arr(vec![obj([("type", text("Buffer")), ("val", obj([("$bytesHex", Json::Str(hex))]))])]));
                }
                new_row[text_index] = RowCell::Synth(SynthCell(json));
            }
            updated.push(new_row);
        }
        tables.push(Arc::new(TableEntry {
            name: entry.name.clone(),
            file_name: entry.file_name.clone(),
            source_name: entry.source_name.clone(),
            source_path: entry.source_path.clone(),
            table: Arc::new(table.with_rows(Some(updated))),
            adjusted: None,
            output: None,
        }));
    }
    let groups: Vec<Vec<usize>> = (0..tables.len()).map(|index| vec![index]).collect();
    call.scope.set_narrowed_output(ResultTaint::data(select_entries(input_taint.as_ref(), input.tables.len(), &groups, true)), false);
    Ok(NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData { tables, source_files: input.source_files.clone() })))))
}
