//! Generated columns and rows: `generaterows` / `generaterowsschema`, `addnewcolumn` and `getcountercolumn`
//! (`executeGenerateRowsNode`, `executeAddNewColumnNode`, `executeGetCounterColumnNode`, `src/nodeExecutor.ts`).
//!
//! Values in these nodes are JS values (`outputValue: any`): a string or a number, or `undefined`, and the arithmetic
//! is JS arithmetic on whatever the flow's config holds - a `numericValue` that arrives as a string (a flow option)
//! concatenates instead of adding. `Option<Json>` is such a value, `None` being `undefined`.
//!
//! Hazards replicated on purpose: audit B5 (`startNumber || 10000`, `parseInt(...) || default`, `numericValue || 1`,
//! so a 0 means the default), B6 (the output column is found by `key.split(":")[1]`, so a column name with a `:` is cut
//! short), B7/B8 (`typeToBuffer`: a non-integer into an `I64` throws, integers wrap) and the counter set: numbers a
//! counter column already holds, numbers the node handed out, and the numbers of every earlier flow of the launch
//! (`CounterState`, reset by `resetCounters`), whose taint every counter output carries (`CounterTaint`).
//! Generated cells hold their value pre-encoded (`Buffer` fields); saved, those bytes are written as they are.
use std::sync::Arc;

use regress::{Flags, Regex};

use crate::context::{FlowContext, UsedNumbers};
use crate::data::{FlowData, TableSelectionData};
use crate::executor::NodeCall;
use crate::js_coerce::{parse_float, parse_int10, replace_literal_with_pattern, to_number};
use crate::json::{obj, Json, JsonObject};
use crate::model::{InputData, NodeResult};
use crate::nodes::tableops::{schema_fields, schema_of, schema_spread, schema_with};
use crate::nodes::tables::rows_of;
use crate::nodes::{config_field, get_node_config};
use crate::tables::{get_table_files_for_pack_and_tables, narrow_files_to_packs_with_tables, PackedTable, RowCell, SynthCell, TableEntry};
use crate::type_to_buffer::type_to_buffer;

type Outcome = Result<NodeResult<FlowData>, String>;
type Value = Option<Json>;

fn text(value: &str) -> Json {
    Json::Str(value.to_string())
}

fn fail(message: &str) -> Outcome {
    Ok(NodeResult::failure(message))
}

/// `String(value)`.
fn js_string(value: &Value) -> String {
    match value {
        None => "undefined".into(),
        Some(json) => json.to_js_string(),
    }
}

/// `a || b` for a config value: the value when truthy.
fn or_default(value: Option<&Json>, default: Json) -> Json {
    match value {
        Some(value) if value.is_truthy() => value.clone(),
        _ => default,
    }
}

fn config_text(value: Option<&Json>) -> String {
    match value {
        Some(value) if value.is_truthy() => value.to_js_string(),
        _ => String::new(),
    }
}

/// `number + value` where the number is the left operand: a string on the right concatenates.
fn add_number(number: f64, other: &Json) -> Json {
    match other {
        Json::Str(_) | Json::Arr(_) | Json::Obj(_) => Json::Str(format!("{}{}", Json::Num(number).to_js_string(), other.to_js_string())),
        _ => Json::Num(number + to_number(Some(other))),
    }
}

fn row_value_json(table: &PackedTable, cell: &RowCell) -> Value {
    match cell {
        RowCell::Synth(cell) => cell.0.get("resolvedKeyValue").cloned(),
        typed => Some(Json::Str(table.resolved(typed))),
    }
}

/// A row with the table it was read from.
#[derive(Clone)]
struct InRow {
    table: Arc<PackedTable>,
    cells: Vec<RowCell>,
}

impl InRow {
    fn index_of(&self, name: &Json) -> Option<usize> {
        let name = name.as_str()?;
        self.table.find_cell_index(&self.cells, name)
    }

    /// `row.find(c => c.name === name)?.resolvedKeyValue`.
    fn value_of(&self, name: &Json) -> Option<Value> {
        self.index_of(name).map(|index| row_value_json(&self.table, &self.cells[index]))
    }
}

fn input_tables(call: &NodeCall<'_, FlowData>) -> Option<Arc<TableSelectionData>> {
    match call.input.one() {
        Some(FlowData::Tables(data)) => Some(Arc::clone(data)),
        _ => None,
    }
}

fn source_files_of(call: &NodeCall<'_, FlowData>, member: &str) -> Result<Vec<Json>, String> {
    match call.input {
        InputData::Null => Err(format!("Cannot read properties of null (reading '{member}')")),
        _ => Ok(input_tables(call).map(|data| data.source_files.clone()).unwrap_or_default()),
    }
}

fn buffer_field(field_type: &str, value: &Json) -> Result<Json, String> {
    let bytes = type_to_buffer(field_type, value)?;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(obj([("type", text("Buffer")), ("val", obj([("$bytesHex", Json::Str(hex))]))]))
}

fn schema_field_type(field: &Json) -> String {
    field.get("field_type").map(Json::to_js_string).unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------------------------
// generaterows

enum Current {
    Number(f64),
    Text(String),
}

struct CounterRun {
    current: Current,
    numbers: std::collections::HashSet<u64>,
    strings: std::collections::HashSet<String>,
    source_column: String,
}

fn counter_key(transformation: &Json) -> String {
    let part = |key: &str| transformation.get(key).map(Json::to_js_string).unwrap_or_else(|| "undefined".into());
    format!("{}:{}", part("targetTableHandleId"), part("outputColumnName"))
}

fn arrays(config: &Json, key: &str) -> Result<Vec<Json>, String> {
    match config.get(key) {
        Some(Json::Arr(items)) => Ok(items.clone()),
        _ => Err(format!("config.{key}.find is not a function")),
    }
}

/// `executeGenerateRowsNode`.
pub fn generate_rows(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>) -> Outcome {
    let Some(config) = get_node_config(call.config, call.text_value).filter(Json::is_truthy) else {
        return fail("Invalid configuration: Invalid configuration");
    };
    if !config.get("transformations").is_some_and(Json::is_truthy) || !config.get("outputTables").is_some_and(Json::is_truthy) {
        return fail("Missing transformations or outputTables in configuration");
    }
    let transformations = arrays(&config, "transformations")?;
    let output_tables = arrays(&config, "outputTables")?;
    let counter_range = transformations.iter().find(|t| t.get("transformationType").and_then(Json::as_str) == Some("counter_range")).cloned();
    let input = input_tables(call);
    let has_input_tables = input.as_ref().is_some_and(|data| !data.tables.is_empty());
    if !has_input_tables && counter_range.is_none() {
        return fail("No input tables found");
    }

    // 2. Rows of every input table.
    let source_entry: Option<Arc<TableEntry>> = if has_input_tables { input.as_ref().map(|data| Arc::clone(&data.tables[0])) } else { None };
    let mut rows: Vec<InRow> = Vec::new();
    if let Some(data) = input.as_ref().filter(|_| has_input_tables) {
        for entry in &data.tables {
            if entry.table.table_schema.is_none() {
                continue;
            }
            if entry.table.rows.is_some() {
                for cells in rows_of(call.scope, &entry.table) {
                    rows.push(InRow { table: Arc::clone(&entry.table), cells: cells.clone() });
                }
            }
        }
    }
    if rows.is_empty() {
        if let Some(range) = &counter_range {
            let int = |key: &str, default: &str| {
                let source = or_default(range.get(key), text(default)).to_js_string();
                let value = parse_int10(&source);
                if value.is_nan() || value == 0.0 { parse_int10(default) } else { value }
            };
            let (start, end, increment) = (int("rangeStart", "1"), int("endNumber", "10"), int("rangeIncrement", "1"));
            let placeholder = Arc::new(PackedTable::hand_built(String::new(), None, Vec::new()));
            let mut i = start;
            while if increment > 0.0 { i <= end } else { i >= end } {
                let cell = SynthCell(obj([
                    ("name", text("__counter_range_value__")),
                    ("resolvedKeyValue", Json::Str(Json::Num(i).to_js_string())),
                    ("type", text("I32")),
                    ("fields", Json::Arr(vec![obj([("type", text("I32")), ("val", Json::Num(i))])])),
                ]));
                rows.push(InRow { table: Arc::clone(&placeholder), cells: vec![RowCell::Synth(cell)] });
                i += increment;
            }
        }
    }
    if rows.is_empty() {
        let source_files = source_files_of(call, "sourceFiles")?;
        let empty = FlowData::Tables(Arc::new(TableSelectionData { tables: Vec::new(), source_files }));
        let mut outputs: Vec<(String, FlowData)> = Vec::new();
        for output in &output_tables {
            put_output(&mut outputs, handle_id(output), empty.clone());
        }
        return Ok(NodeResult::ok(Some(FlowData::Multi(Arc::new(outputs)))));
    }

    // 3. Counters.
    let mut counters: Vec<(String, CounterRun)> = Vec::new();
    for transformation in &transformations {
        if transformation.get("transformationType").and_then(Json::as_str) != Some("counter") {
            continue;
        }
        let start = or_default(transformation.get("startNumber"), Json::Num(10000.0));
        let source_column = transformation.get("sourceColumn").cloned();
        let mut existing: Vec<f64> = Vec::new();
        for row in &rows {
            if let Some(value) = source_column.as_ref().and_then(|name| row.value_of(name)) {
                let number = parse_float(&js_string(&value));
                if !number.is_nan() {
                    existing.push(number.floor());
                }
            }
        }
        let source_name = source_column.as_ref().map(Json::to_js_string).unwrap_or_else(|| "undefined".into());
        ctx.counters.taint.read_and_merge(call.scope, &source_name);
        let global = ctx.counters.used.entry(source_name.clone()).or_default();
        for value in &existing {
            global.numbers.insert(UsedNumbers::number_key(*value));
        }
        let mut numbers: std::collections::HashSet<u64> = existing.iter().map(|value| UsedNumbers::number_key(*value)).collect();
        numbers.extend(global.numbers.iter().copied());
        let strings = global.strings.clone();
        let current = match &start {
            Json::Str(text) => Current::Text(text.clone()),
            other => Current::Number(to_number(Some(other))),
        };
        let state = CounterRun { current, numbers, strings, source_column: source_name };
        let key = counter_key(transformation);
        match counters.iter_mut().find(|(candidate, _)| *candidate == key) {
            Some(slot) => slot.1 = state,
            None => counters.push((key, state)),
        }
    }

    // 4. Transformations per row.
    let mut data: Vec<(String, Vec<Value>)> = Vec::new();
    for (row_index, row) in rows.iter().enumerate() {
        let mut skip = false;
        for t in &transformations {
            let kind = t.get("transformationType").and_then(Json::as_str).unwrap_or("");
            if kind != "filterequal" && kind != "filternotequal" {
                continue;
            }
            let Some(column) = t.get("sourceColumn") else { continue };
            let Some(index) = row.index_of(column) else { continue };
            let cell_value = row.table.key_text(&row.cells[index]);
            let filter_value = or_default(t.get("filterValue"), text(""));
            let equal = matches!(&filter_value, Json::Str(wanted) if *wanted == cell_value);
            if (kind == "filterequal" && equal) || (kind == "filternotequal" && !equal) {
                skip = true;
                break;
            }
        }
        if skip {
            continue;
        }
        let mut chained: Vec<(String, Value)> = Vec::new();
        for t in &transformations {
            let kind = t.get("transformationType").and_then(Json::as_str).unwrap_or("").to_string();
            let source_name = t.get("sourceColumn");
            let chained_name = source_name.map(Json::to_js_string);
            let from_chain = chained_name.as_ref().and_then(|name| chained.iter().find(|(key, _)| key == name)).map(|(_, value)| value.clone());
            let mut found = from_chain.is_some();
            let mut output: Value = None;
            if let Some(previous) = from_chain {
                // The fake source cell holds `String(previous)`.
                output = Some(Json::Str(js_string(&previous)));
            } else if let Some(name) = source_name {
                if let Some(index) = row.index_of(name) {
                    found = true;
                    output = row_value_json(&row.table, &row.cells[index]);
                }
            }
            if !found {
                match kind.as_str() {
                    "add" | "subtract" | "multiply" | "divide" => {
                        let one = matches!(t.get("numericValue"), Some(Json::Num(value)) if *value == 1.0);
                        output = Some(Json::Num(if kind == "add" && one { -1.0 } else { 0.0 }));
                    }
                    "counter" => output = Some(Json::Num(0.0)),
                    "filterequal" | "filternotequal" => continue,
                    _ => output = Some(text("")),
                }
            }
            match kind.as_str() {
                "prefix" => output = Some(Json::Str(format!("{}{}", config_text(t.get("prefix")), js_string(&output)))),
                "suffix" => output = Some(Json::Str(format!("{}{}", js_string(&output), config_text(t.get("suffix"))))),
                "add" | "subtract" | "multiply" | "divide" => {
                    let number = parse_float(&js_string(&output));
                    let operand = or_default(t.get("numericValue"), Json::Num(if kind == "add" || kind == "subtract" { 0.0 } else { 1.0 }));
                    output = Some(if number.is_nan() {
                        Json::Num(0.0)
                    } else {
                        match kind.as_str() {
                            "add" => add_number(number, &operand),
                            "subtract" => Json::Num(number - to_number(Some(&operand))),
                            "multiply" => Json::Num(number * to_number(Some(&operand))),
                            _ => {
                                if matches!(&operand, Json::Num(value) if *value == 0.0) {
                                    Json::Num(0.0)
                                } else {
                                    Json::Num(number / to_number(Some(&operand)))
                                }
                            }
                        }
                    });
                }
                "concatenate" => output = Some(Json::Str(js_string(&output))),
                "counter" => {
                    let key = counter_key(t);
                    match counters.iter_mut().find(|(candidate, _)| *candidate == key) {
                        None => output = Some(Json::Num(0.0)),
                        Some((_, state)) => {
                            let global = ctx.counters.used.entry(state.source_column.clone()).or_default();
                            match &state.current {
                                Current::Number(start) => {
                                    let mut candidate = *start;
                                    while state.numbers.contains(&UsedNumbers::number_key(candidate)) {
                                        candidate += 1.0;
                                    }
                                    state.numbers.insert(UsedNumbers::number_key(candidate));
                                    global.numbers.insert(UsedNumbers::number_key(candidate));
                                    state.current = Current::Number(candidate + 1.0);
                                    output = Some(Json::Num(candidate));
                                }
                                Current::Text(start) => {
                                    // `"5" + 1` is `"51"`: the candidate stays a string and never meets a number.
                                    let mut candidate = start.clone();
                                    while state.strings.contains(&candidate) {
                                        candidate = format!("{candidate}1");
                                    }
                                    state.strings.insert(candidate.clone());
                                    global.strings.insert(candidate.clone());
                                    state.current = Current::Text(format!("{candidate}1"));
                                    output = Some(Json::Str(candidate));
                                }
                            }
                        }
                    }
                }
                "counter_range" => {
                    let from_cell = row.cells.iter().enumerate().find(|(index, cell)| row.table.cell_name(*index, cell) == "__counter_range_value__");
                    if let Some((_, cell)) = from_cell {
                        let value = parse_int10(&js_string(&row_value_json(&row.table, cell)));
                        output = Some(Json::Num(if value.is_nan() || value == 0.0 { 0.0 } else { value }));
                    } else {
                        let start = parse_int10(&or_default(t.get("rangeStart"), text("1")).to_js_string());
                        let start = if start.is_nan() || start == 0.0 { 1.0 } else { start };
                        let increment = parse_int10(&or_default(t.get("rangeIncrement"), text("1")).to_js_string());
                        let increment = if increment.is_nan() || increment == 0.0 { 1.0 } else { increment };
                        output = Some(Json::Num(start + row_index as f64 * increment));
                    }
                }
                "filterequal" | "filternotequal" => continue,
                _ => {}
            }
            let key = counter_key(t);
            match data.iter_mut().find(|(candidate, _)| *candidate == key) {
                Some(slot) => slot.1.push(output.clone()),
                None => data.push((key, vec![output.clone()])),
            }
            if let Some(name) = t.get("outputColumnName").filter(|name| name.is_truthy()) {
                let name = name.to_js_string();
                match chained.iter_mut().find(|(candidate, _)| *candidate == name) {
                    Some(slot) => slot.1 = output,
                    None => chained.push((name, output)),
                }
            }
        }
    }

    // 5. The output tables.
    let source_files = source_files_of(call, "sourceFiles")?;
    let mut outputs: Vec<(String, FlowData)> = Vec::new();
    for output in &output_tables {
        let existing_name = output.get("existingTableName").map(Json::to_js_string).unwrap_or_default();
        let is_custom = existing_name == "__custom_schema__";
        let schema_json: Json = if is_custom {
            let columns = match config.get("customSchemaData") {
                Some(Json::Arr(columns)) if !columns.is_empty() => columns.clone(),
                _ => return fail("Custom schema selected but no schema data connected. Please connect a Custom Schema node."),
            };
            let fields: Vec<Json> = columns
                .iter()
                .enumerate()
                .map(|(index, column)| {
                    let mut field = JsonObject::new();
                    field.insert("name", column.get("name").cloned().unwrap_or(Json::Null));
                    field.insert("field_type", column.get("type").cloned().unwrap_or(Json::Null));
                    field.insert("is_key", Json::Bool(index == 0));
                    field.insert("default_value", text(""));
                    field.insert("is_filename", Json::Bool(false));
                    field.insert("is_reference", Json::Arr(Vec::new()));
                    field.insert("description", text(""));
                    field.insert("ca_order", Json::Num(index as f64));
                    field.insert("is_bitwise", Json::Num(0.0));
                    field.insert("enum_values", Json::Obj(JsonObject::new()));
                    Json::Obj(field)
                })
                .collect();
            obj([("version", Json::Num(1.0)), ("fields", Json::Arr(fields))])
        } else {
            let own = config.get("DBNameToDBVersions").filter(|value| matches!(value, Json::Obj(map) if !map.is_empty()));
            let table_versions = own.unwrap_or(&ctx.env.schemas).get(&existing_name).and_then(Json::as_arr).cloned().unwrap_or_default();
            if table_versions.is_empty() {
                return fail(&format!("Table schema \"{existing_name}\" not found"));
            }
            let mut chosen = table_versions[0].clone();
            match output.get("tableVersion") {
                Some(wanted) => {
                    if let Some(found) = table_versions.iter().find(|version| version.get("version") == Some(wanted)) {
                        chosen = found.clone();
                    }
                }
                None => {
                    let default = ctx.env.default_table_versions.get(&existing_name).filter(|value| value.is_truthy()).cloned();
                    if let Some(default) = default {
                        let wanted = to_number(Some(&default));
                        if let Some(found) = table_versions.iter().find(|version| to_number(version.get("version")) == wanted) {
                            chosen = found.clone();
                        }
                    }
                }
            }
            chosen
        };
        let Some(schema) = schema_of(schema_json.clone()) else { return Err("Cannot read the schema of the output table".into()) };
        let fields: Vec<Json> = schema_json.get("fields").and_then(Json::as_arr).cloned().unwrap_or_default();
        let handle = handle_id(output);
        // The values of this table's columns by `key.split(":")`, as TypeScript splits them (B6).
        let mut table_data: Vec<(String, &Vec<Value>)> = Vec::new();
        for (key, values) in &data {
            let mut parts = key.split(':');
            let (table_id, column) = (parts.next().unwrap_or(""), parts.next());
            if table_id == handle {
                let column = column.map(str::to_string).unwrap_or_default();
                match table_data.iter_mut().find(|(candidate, _)| *candidate == column) {
                    Some(slot) => slot.1 = values,
                    None => table_data.push((column, values)),
                }
            }
        }
        let row_count = table_data.first().map_or(0, |(_, values)| values.len());
        let static_values = output.get("staticValues");
        let mut cells: Vec<SynthCell> = Vec::new();
        for row_index in 0..row_count {
            for field in &fields {
                let name = field.get("name").map(Json::to_js_string).unwrap_or_default();
                let field_type = schema_field_type(field);
                let first_field = fields.iter().find(|candidate| candidate.get("name").map(Json::to_js_string).as_deref() == Some(name.as_str())).unwrap_or(field);
                let value: Value = if let Some((_, values)) = table_data.iter().find(|(candidate, _)| *candidate == name) {
                    values.get(row_index).cloned().flatten()
                } else if let Some(static_value) = static_values.and_then(|statics| statics.get(&name)) {
                    Some(static_value.clone())
                } else if field_type.starts_with("Optional") {
                    Some(text(""))
                } else {
                    match field_type.as_str() {
                        "I32" | "I64" | "I16" | "F32" | "F64" | "Boolean" => Some(Json::Num(0.0)),
                        _ => Some(text("")),
                    }
                };
                let field_type = schema_field_type(first_field);
                let converted = match field_type.as_str() {
                    "I32" | "F32" | "I64" | "F64" | "I16" => {
                        let number = to_number(value.as_ref());
                        Json::Num(if number.is_nan() || number == 0.0 { 0.0 } else { number })
                    }
                    "Boolean" => {
                        let truthy = matches!(&value, Some(Json::Str(text)) if text == "true") || matches!(&value, Some(Json::Bool(true))) || matches!(&value, Some(Json::Num(number)) if *number == 1.0);
                        Json::Num(if truthy { 1.0 } else { 0.0 })
                    }
                    _ => Json::Str(js_string(&value)),
                };
                let buffer = buffer_field(&field_type, &converted)?;
                let is_key = first_field.get("is_key").is_some_and(Json::is_truthy);
                cells.push(SynthCell(obj([
                    ("name", Json::Str(name)),
                    ("resolvedKeyValue", Json::Str(js_string(&value))),
                    ("type", Json::Str(field_type)),
                    ("fields", Json::Arr(vec![buffer])),
                    ("isKey", Json::Bool(is_key)),
                ])));
            }
        }
        let output_name = if is_custom { format!("custom_{handle}") } else { existing_name.clone() };
        let version = schema.parsed.version;
        let entry = match &source_entry {
            Some(source) => {
                let mut table = source.table.with_synthetic_cells(Some(Arc::clone(&schema)), cells);
                table.version = Some(version);
                TableEntry {
                    name: output_name,
                    file_name: source.file_name.clone(),
                    source_name: source.source_name.clone(),
                    source_path: source.source_path.clone(),
                    table: Arc::new(table),
                    adjusted: None,
                    output: None,
                }
            }
            None => {
                let mut table = PackedTable::hand_built(format!("db\\{output_name}\\generated"), Some(Arc::clone(&schema)), cells);
                table.version = Some(version);
                TableEntry {
                    file_name: format!("db\\{output_name}\\generated"),
                    name: output_name,
                    source_name: "generated.pack".into(),
                    source_path: String::new(),
                    table: Arc::new(table),
                    adjusted: None,
                    output: None,
                }
            }
        };
        let selection = FlowData::Tables(Arc::new(TableSelectionData { tables: vec![Arc::new(entry)], source_files: source_files.clone() }));
        put_output(&mut outputs, handle, selection);
    }
    Ok(NodeResult::ok(Some(FlowData::Multi(Arc::new(outputs)))))
}

fn handle_id(output: &Json) -> String {
    output.get("handleId").map(Json::to_js_string).unwrap_or_else(|| "undefined".into())
}

/// `outputs[handleId] = value`: a repeated key keeps its first place.
fn put_output(outputs: &mut Vec<(String, FlowData)>, handle: String, value: FlowData) {
    match outputs.iter_mut().find(|(key, _)| *key == handle) {
        Some(slot) => slot.1 = value,
        None => outputs.push((handle, value)),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// addnewcolumn

/// `String.prototype.replace(new RegExp(pattern, "g"), template)`; `None` when the pattern does not compile.
pub(crate) fn regex_replace_all(pattern: &str, subject: &str, template: &str) -> Option<String> {
    let subject: Vec<u16> = subject.encode_utf16().collect();
    let template: Vec<u16> = template.encode_utf16().collect();
    let (out, _) = regex_replace_units(pattern, &subject, &template).ok()?;
    Some(String::from_utf16_lossy(&out))
}

/// The same replacement on UTF-16 text, with the number of matches; the error is the engine's reason for refusing the pattern.
pub(crate) fn regex_replace_units(pattern: &str, subject: &[u16], template: &[u16]) -> Result<(Vec<u16>, usize), String> {
    let matches = regex_replace_ranges(pattern, subject, template)?;
    let mut out: Vec<u16> = Vec::new();
    let mut last = 0usize;
    for (start, end, replacement) in &matches {
        out.extend_from_slice(&subject[last..*start]);
        out.extend_from_slice(replacement);
        last = *end;
    }
    out.extend_from_slice(&subject[last..]);
    Ok((out, matches.len()))
}

/// Every match of `new RegExp(pattern, "g")` with its `GetSubstitution` text: `(start, end, replacement)` in UTF-16 units.
pub(crate) fn regex_replace_ranges(pattern: &str, subject: &[u16], template: &[u16]) -> Result<Vec<(usize, usize, Vec<u16>)>, String> {
    let pattern_units: Vec<u32> = pattern.encode_utf16().map(u32::from).collect();
    let regex = Regex::from_unicode(pattern_units.into_iter(), Flags::default()).map_err(|error| error.text)?;
    let mut out = Vec::new();
    let mut last = 0usize;
    for found in regex.find_from_ucs2(subject, 0) {
        let range = found.range();
        if range.start < last {
            continue;
        }
        out.push((range.start, range.end, substitution(template, subject, &found)));
        last = range.end;
    }
    Ok(out)
}

/// `GetSubstitution` of `$$`, `$&`, `` $` ``, `$'`, `$n`, `$nn` and `$<name>`.
fn substitution(template: &[u16], subject: &[u16], found: &regress::Match) -> Vec<u16> {
    let captures = found.captures.len();
    let range = found.range();
    let mut out: Vec<u16> = Vec::new();
    let mut index = 0;
    let digit = |unit: u16| (u16::from(b'0')..=u16::from(b'9')).contains(&unit).then(|| usize::from(unit - u16::from(b'0')));
    while index < template.len() {
        let unit = template[index];
        if unit != u16::from(b'$') || index + 1 >= template.len() {
            out.push(unit);
            index += 1;
            continue;
        }
        let next = template[index + 1];
        if next == u16::from(b'$') {
            out.push(u16::from(b'$'));
            index += 2;
        } else if next == u16::from(b'&') {
            out.extend_from_slice(&subject[range.clone()]);
            index += 2;
        } else if next == u16::from(b'`') {
            out.extend_from_slice(&subject[..range.start]);
            index += 2;
        } else if next == u16::from(b'\'') {
            out.extend_from_slice(&subject[range.end..]);
            index += 2;
        } else if let Some(first) = digit(next) {
            let two = template.get(index + 2).and_then(|unit| digit(*unit)).map(|second| first * 10 + second).filter(|number| (1..=captures).contains(number));
            let (number, width) = match two {
                Some(number) => (number, 3),
                None if (1..=captures).contains(&first) => (first, 2),
                None => {
                    out.push(unit);
                    index += 1;
                    continue;
                }
            };
            if let Some(group) = found.group(number) {
                out.extend_from_slice(&subject[group]);
            }
            index += width;
        } else if next == u16::from(b'<') && found.named_groups().next().is_some() {
            match template[index + 2..].iter().position(|unit| *unit == u16::from(b'>')) {
                Some(close) => {
                    let name = String::from_utf16_lossy(&template[index + 2..index + 2 + close]);
                    if let Some(group) = found.named_group(&name) {
                        out.extend_from_slice(&subject[group]);
                    }
                    index += close + 3;
                }
                None => {
                    out.push(unit);
                    index += 1;
                }
            }
        } else {
            out.push(unit);
            index += 1;
        }
    }
    out
}

fn is_filter(kind: &str) -> bool {
    kind == "filterequal" || kind == "filternotequal"
}

/// `startsWith` and friends on the resolved text of a cell.
fn condition_holds(t: &Json, row: &InRow) -> bool {
    let (Some(column), Some(operator)) = (t.get("conditionColumn").filter(|v| v.is_truthy()), t.get("conditionOperator").filter(|v| v.is_truthy())) else {
        return true;
    };
    let wanted = match t.get("conditionValue") {
        None | Some(Json::Null) => String::new(),
        Some(value) => value.to_js_string(),
    };
    let cell_value = match row.value_of(column) {
        Some(Some(Json::Null)) | Some(None) | None => String::new(),
        Some(Some(value)) => value.to_js_string(),
    };
    match operator.as_str() {
        Some("startsWith") => cell_value.starts_with(&wanted),
        Some("equals") => cell_value == wanted,
        Some("notEquals") => cell_value != wanted,
        Some("contains") => cell_value.contains(&wanted),
        _ => true,
    }
}

/// `executeAddNewColumnNode`.
pub fn add_new_column(call: &mut NodeCall<'_, FlowData>) -> Outcome {
    let Some(config) = get_node_config(call.config, call.text_value).filter(Json::is_truthy) else {
        return fail("Invalid configuration: Invalid configuration");
    };
    if !config.get("transformations").is_some_and(Json::is_truthy) {
        return fail("Missing transformations in configuration");
    }
    if matches!(call.input, InputData::Null) {
        return Err("Cannot read properties of null (reading 'tables')".into());
    }
    let transformations = arrays(&config, "transformations")?;
    let Some(input) = input_tables(call).filter(|data| !data.tables.is_empty()) else { return fail("No input tables found") };

    let kind_of = |t: &Json| t.get("transformationType").and_then(Json::as_str).unwrap_or("").to_string();
    let overwrites = |t: &Json| matches!(t.get("overwriteSource"), Some(Json::Bool(true))) && !is_filter(&kind_of(t));

    let mut tables: Vec<Arc<TableEntry>> = Vec::new();
    for entry in &input.tables {
        let table = &entry.table;
        let (Some(schema), true) = (table.table_schema.clone(), table.rows.is_some()) else {
            tables.push(Arc::clone(entry));
            continue;
        };
        let schema_names: Vec<String> = schema.parsed.fields.iter().map(|field| field.name.clone()).collect();
        let for_table: Vec<&Json> = transformations
            .iter()
            .filter(|t| match t.get("sourceColumn").filter(|value| value.is_truthy()) {
                None => true,
                Some(column) => schema_names.contains(&column.to_js_string()),
            })
            .collect();
        let source_rows: Vec<InRow> = rows_of(call.scope, table).iter().map(|cells| InRow { table: Arc::clone(table), cells: cells.clone() }).collect();
        if for_table.is_empty() || source_rows.is_empty() {
            tables.push(Arc::clone(entry));
            continue;
        }

        let mut transformed: Vec<Vec<Value>> = vec![Vec::new(); for_table.len()];
        let mut filtered: std::collections::HashSet<usize> = std::collections::HashSet::new();
        for (row_index, row) in source_rows.iter().enumerate() {
            let mut chained: Vec<(Option<String>, Value)> = Vec::new();
            for t in &for_table {
                let kind = kind_of(t);
                let source = t.get("sourceColumn");
                let source_key = source.map(Json::to_js_string);
                let previous = chained.iter().find(|(key, _)| *key == source_key).map(|(_, value)| value.clone());
                let mut output: Value = match previous {
                    Some(value) => value,
                    None => match source.and_then(|name| row.value_of(name)) {
                        Some(Some(Json::Null)) | Some(None) | None => Some(text("")),
                        Some(value) => value,
                    },
                };
                let output_key = t.get("outputColumnName").map(Json::to_js_string);
                if !is_filter(&kind) && !condition_holds(t, row) {
                    set_chained(&mut chained, output_key, output);
                    continue;
                }
                match kind.as_str() {
                    "prefix" => output = Some(Json::Str(format!("{}{}", config_text(t.get("prefix")), js_string(&output)))),
                    "suffix" => output = Some(Json::Str(format!("{}{}", js_string(&output), config_text(t.get("suffix"))))),
                    "add" | "subtract" | "multiply" => {
                        let number = parse_float(&js_string(&output));
                        let operand = or_default(t.get("numericValue"), Json::Num(if kind == "multiply" { 1.0 } else { 0.0 }));
                        output = Some(match kind.as_str() {
                            "add" => add_number(number, &operand),
                            "subtract" => Json::Num(number - to_number(Some(&operand))),
                            _ => Json::Num(number * to_number(Some(&operand))),
                        });
                    }
                    "divide" => {
                        let divisor = or_default(t.get("numericValue"), Json::Num(1.0));
                        output = Some(if matches!(&divisor, Json::Num(value) if *value == 0.0) {
                            Json::Num(0.0)
                        } else {
                            Json::Num(parse_float(&js_string(&output)) / to_number(Some(&divisor)))
                        });
                    }
                    "rename_whole" => {
                        if js_string(&output) == config_text(t.get("matchValue")) {
                            output = Some(Json::Str(config_text(t.get("replaceValue"))));
                        }
                    }
                    "rename_substring" => {
                        let find = config_text(t.get("findSubstring"));
                        if !find.is_empty() {
                            output = Some(Json::Str(replace_literal_with_pattern(&js_string(&output), &find, &config_text(t.get("replaceValue")))));
                        }
                    }
                    "replace_substring_whole" => {
                        let search = config_text(t.get("findSubstring"));
                        if !search.is_empty() && js_string(&output).contains(&search) {
                            output = Some(Json::Str(config_text(t.get("replaceValue"))));
                        }
                    }
                    "regex_replace" => {
                        let pattern = config_text(t.get("regexPattern"));
                        if !pattern.is_empty() {
                            if let Some(replaced) = regex_replace_all(&pattern, &js_string(&output), &config_text(t.get("regexReplacement"))) {
                                output = Some(Json::Str(replaced));
                            }
                        }
                    }
                    "filterequal" if js_string(&output) == config_text(t.get("filterValue")) => {
                        filtered.insert(row_index);
                    }
                    "filternotequal" if js_string(&output) != config_text(t.get("filterValue")) => {
                        filtered.insert(row_index);
                    }
                    _ => {}
                }
                set_chained(&mut chained, output_key, output);
            }
            for (index, t) in for_table.iter().enumerate() {
                let key = t.get("outputColumnName").map(Json::to_js_string);
                transformed[index].push(chained.iter().find(|(candidate, _)| *candidate == key).and_then(|(_, value)| value.clone()));
            }
        }

        // The output table: the original columns (overwritten in place where asked) plus the new ones.
        let input_fields = schema_fields(table);
        let mut cells: Vec<RowCell> = Vec::new();
        for (row_index, row) in source_rows.iter().enumerate() {
            if filtered.contains(&row_index) {
                continue;
            }
            let mut overwritten = row.cells.clone();
            for (index, t) in for_table.iter().enumerate() {
                if !overwrites(t) {
                    continue;
                }
                let Some(name) = t.get("sourceColumn") else { continue };
                let Some(cell_index) = row.index_of(name) else { continue };
                let value = match transformed[index].get(row_index).cloned().flatten() {
                    None | Some(Json::Null) => String::new(),
                    Some(value) => value.to_js_string(),
                };
                let current = row_value_json(&row.table, &overwritten[cell_index]);
                if matches!(&current, Some(Json::Str(text)) if *text == value) {
                    continue;
                }
                let field_type = input_fields.get(cell_index).map(schema_field_type).unwrap_or_else(|| "StringU8".to_string());
                let mut json = row.table.cell_synth(&row.table.columns(), cell_index, &overwritten[cell_index]).0;
                if let Json::Obj(object) = &mut json {
                    object.insert("resolvedKeyValue", Json::Str(value.clone()));
                    object.insert("type", text("Buffer"));
                    object.insert("fields", Json::Arr(vec![buffer_field(&field_type, &Json::Str(value))?]));
                }
                overwritten[cell_index] = RowCell::Synth(SynthCell(json));
            }
            cells.extend(overwritten);
            for (index, t) in for_table.iter().enumerate() {
                if is_filter(&kind_of(t)) || overwrites(t) {
                    continue;
                }
                let value = match transformed[index].get(row_index).cloned().flatten() {
                    None | Some(Json::Null) => String::new(),
                    Some(value) => value.to_js_string(),
                };
                cells.push(RowCell::Synth(SynthCell(obj([
                    ("name", t.get("outputColumnName").cloned().unwrap_or(Json::Null)),
                    ("resolvedKeyValue", Json::Str(value.clone())),
                    ("type", text("StringU8")),
                    ("fields", Json::Arr(vec![buffer_field("StringU8", &Json::Str(value))?])),
                    ("isKey", Json::Bool(false)),
                ]))));
            }
        }
        let mut fields = input_fields;
        for t in &for_table {
            if is_filter(&kind_of(t)) || overwrites(t) {
                continue;
            }
            let mut field = JsonObject::new();
            field.insert("name", t.get("outputColumnName").cloned().unwrap_or(Json::Null));
            field.insert("field_type", text("StringU8"));
            field.insert("is_key", Json::Bool(false));
            field.insert("default_value", text(""));
            field.insert("is_filename", Json::Bool(false));
            field.insert("is_reference", Json::Arr(Vec::new()));
            field.insert("description", Json::Str(format!("Generated column from {}({})", kind_of(t), t.get("sourceColumn").map(Json::to_js_string).unwrap_or_else(|| "undefined".into()))));
            field.insert("ca_order", Json::Num(-1.0));
            field.insert("is_bitwise", Json::Num(0.0));
            field.insert("enum_values", Json::Obj(JsonObject::new()));
            fields.push(Json::Obj(field));
        }
        let Some(extended) = schema_spread(table, fields) else { return Err("Cannot read the extended schema".into()) };
        let version = extended.parsed.version;
        let mut built = table.with_rows(None);
        built.version = Some(version);
        built.table_schema = Some(Arc::clone(&extended));
        let grouped = regroup(&extended, cells);
        built = built.with_rows(Some(grouped.0));
        built.tail = grouped.1;
        built.version = Some(version);
        tables.push(Arc::new(TableEntry {
            name: entry.name.clone(),
            file_name: entry.file_name.clone(),
            source_name: entry.source_name.clone(),
            source_path: entry.source_path.clone(),
            table: Arc::new(built),
            adjusted: None,
            output: None,
        }));
    }
    Ok(NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData { tables, source_files: input.source_files.clone() })))))
}

fn set_chained(chained: &mut Vec<(Option<String>, Value)>, key: Option<String>, value: Value) {
    match chained.iter_mut().find(|(candidate, _)| *candidate == key) {
        Some(slot) => slot.1 = value,
        None => chained.push((key, value)),
    }
}

/// `chunkSchemaIntoRows` over cells that are already `RowCell`s (typed cells keep their decoded form).
fn regroup(schema: &crate::tables::SchemaVersion, cells: Vec<RowCell>) -> (Vec<Vec<RowCell>>, Vec<SynthCell>) {
    let width = schema.parsed.fields.len();
    let mut rows: Vec<Vec<RowCell>> = Vec::new();
    let mut tail: Vec<SynthCell> = Vec::new();
    let Some(count) = cells.len().checked_div(width) else { return (rows, Vec::new()) };
    let whole = count * width;
    for (index, cell) in cells.into_iter().enumerate() {
        if index >= whole {
            if let RowCell::Synth(cell) = cell {
                tail.push(cell);
            }
        } else if index.is_multiple_of(width) {
            rows.push(vec![cell]);
        } else {
            rows.last_mut().expect("a row was started").push(cell);
        }
    }
    (rows, tail)
}

// ---------------------------------------------------------------------------------------------------------------
// getcountercolumn

/// `executeGetCounterColumnNode`.
pub fn get_counter_column(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>) -> Outcome {
    let Some(pack_files) = call.input.one().and_then(FlowData::as_json).filter(|json| json.get("type").and_then(Json::as_str) == Some("PackFiles")).cloned() else {
        return fail("Invalid input: Expected PackFiles data");
    };
    let Some(parsed) = get_node_config(call.config, call.text_value).filter(Json::is_truthy) else {
        return fail("Invalid configuration: Failed to parse node settings");
    };
    let parsed = Some(parsed);
    let selected_table = config_text(config_field(&parsed, "selectedTable"));
    let selected_column = config_text(config_field(&parsed, "selectedColumn"));
    let mut new_column = config_text(config_field(&parsed, "newColumnName"));
    let files: Vec<Json> = pack_files.get("files").and_then(Json::as_arr).cloned().unwrap_or_default();
    let empty = |files: &Vec<Json>| NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData { tables: Vec::new(), source_files: files.clone() }))));
    if selected_table.is_empty() || selected_column.is_empty() {
        return Ok(empty(&files));
    }
    if new_column.is_empty() {
        new_column = format!("counter_{selected_column}");
    }
    let table_name = if selected_table.starts_with("db\\") { selected_table.clone() } else { format!("db\\{selected_table}") };

    let mut collected: Vec<SynthCell> = Vec::new();
    let mut source_packs: Vec<(String, String)> = Vec::new();
    let narrowed = narrow_files_to_packs_with_tables(ctx, &files, std::slice::from_ref(&table_name));
    for file in &narrowed {
        if !file.get("loaded").is_some_and(Json::is_truthy) {
            continue;
        }
        let Some(path) = file.get("path").and_then(Json::as_str) else { continue };
        let Ok((source_name, source_path, matching)) = get_table_files_for_pack_and_tables(ctx, call.scope, path, std::slice::from_ref(&table_name)) else { continue };
        let tables = matching.into_iter().next().unwrap_or_default();
        for table in &tables {
            if !table.has_schema_rows() {
                continue;
            }
            let columns = table.columns();
            for row in rows_of(call.scope, table) {
                if let Some(index) = table.find_cell_index(row, &selected_column) {
                    collected.push(table.cell_synth(&columns, index, &row[index]).renamed(&new_column));
                }
            }
        }
        if !tables.is_empty() {
            source_packs.push((source_name, source_path));
        }
    }
    if collected.is_empty() {
        return Ok(empty(&files));
    }
    let first_type = collected[0].0.get("type").filter(|value| value.is_truthy()).cloned().unwrap_or_else(|| text("StringU8"));
    let mut field = JsonObject::new();
    field.insert("name", text(&new_column));
    field.insert("field_type", first_type);
    field.insert("is_key", Json::Bool(false));
    field.insert("default_value", text(""));
    field.insert("is_filename", Json::Bool(false));
    field.insert("is_reference", Json::Arr(Vec::new()));
    field.insert("description", Json::Str(format!("Counter from {selected_table}.{selected_column}")));
    field.insert("ca_order", Json::Num(0.0));
    field.insert("is_bitwise", Json::Num(0.0));
    field.insert("enum_values", Json::Obj(JsonObject::new()));
    let schema = schema_with(Json::Num(1.0), vec![Json::Obj(field)]);
    let table = PackedTable::hand_built(format!("db\\_counter_{selected_table}"), schema, collected);
    let (source_name, source_path) = source_packs.first().cloned().unwrap_or_default();
    let entry = TableEntry {
        name: format!("_counter_{selected_table}"),
        file_name: format!("db\\_counter_{selected_table}"),
        source_name,
        source_path,
        table: Arc::new(table),
        adjusted: None,
        output: None,
    };
    Ok(NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData { tables: vec![Arc::new(entry)], source_files: files })))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regex_replacement_follows_get_substitution() {
        // Values from Node: "wh_inf_a".replace(/^wh_(\w+)_(\w)$/g, "[$2/$1/$&/$$/$3/$0]").
        assert_eq!(regex_replace_all("^wh_(\\w+)_(\\w)$", "wh_inf_a", "[$2/$1/$&/$$/$3/$0]").as_deref(), Some("[a/inf/wh_inf_a/$/$3/$0]"));
        assert_eq!(regex_replace_all("(?<x>b)", "abab", "<$<x>>").as_deref(), Some("a<b>a<b>"));
        assert_eq!(regex_replace_all("x*", "ab", "-").as_deref(), Some("-a-b-"));
        assert_eq!(regex_replace_all("(unclosed", "ab", "-"), None);
        assert_eq!(regex_replace_all("a", "banana", "$`|$'").as_deref(), Some("bb|nananban|nanbanan|"));
    }

    #[test]
    fn js_operators_on_config_values() {
        assert_eq!(add_number(5.0, &Json::Str("3".into())), Json::Str("53".into()));
        assert_eq!(add_number(5.0, &Json::Num(3.0)), Json::Num(8.0));
        assert_eq!(parse_int10("  -12abc"), -12.0);
        assert!(parse_int10("abc").is_nan());
        assert_eq!(parse_int10("1e5"), 1.0);
    }
}
