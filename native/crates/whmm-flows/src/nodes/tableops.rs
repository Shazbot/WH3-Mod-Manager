//! The table operations: `indextable`, `lookup`, `flattennested`, `extracttable`, `aggregatenested`, `groupby` and
//! `combinesametables` (`nodeExecutor.ts` `executeIndexTableNode` .. `executeCombineSameTablesNode`).
//!
//! These nodes build tables by hand: cells are copied with a new `name` (`{...cell, name}`), aggregate cells carry JS
//! numbers (`resolvedKeyValue: 2.5`, an `I32` field holding a float), a left join fills the unmatched side with
//! `Buffer` fields, and the new `tableSchema` is derived from the first row. The result is therefore a table of
//! `SynthCell`s whose rows are read back through `chunkSchemaIntoRows`, so a row that is shorter or longer than the
//! schema shifts every later row exactly as TypeScript's does (`PackedTable::with_synthetic_cells`).
//!
//! Hazards reproduced on purpose (see the fixtures `tableops-*`):
//! * `indextable` keys rows with `|`, `lookup` auto-indexes with `||`; a row without an index column is skipped by
//!   `indextable`, while `lookup` skips only the missing key part.
//! * `String(cell.resolvedKeyValue || "")`: a falsy value, including the number 0, becomes the empty string.
//! * `lookup`'s joined schema comes from the *first* source table and the first indexed table only; `anti` keeps the
//!   source names unprefixed; an unknown `joinType` behaves like `inner` but is named `joined`.
//! * `flattennested` and `extracttable` derive their schema from the first output row, so a later row of another
//!   shape misaligns.
//! * `aggregatenested` compares with `parseFloat` on both sides and an unknown operator passes the row.
//! * `groupby` keeps a row whose group column is missing under the shorter key; its `max`/`min` follow
//!   `Math.max` / `Math.min` (the sign of zero); `first` / `last` keep the raw `resolvedKeyValue` (a number stays one).
//! * `combinesametables` appends later tables' rows as hand-built cells so each keeps reading from its own payload.
//!
//! The `IndexedTable` payload's `indexMap` is written as `{"$map": [[key, rows], ...]}` (see `data.rs`).
use std::collections::HashMap;
use std::sync::Arc;

use whmm_core::collation;
use whmm_core::db::DbVersion;

use crate::data::{FlowData, IndexedData, JoinRow, NestedData, NestedRow, TableSelectionData};
use crate::executor::NodeCall;
use crate::js_coerce::{parse_float, to_number};
use crate::json::{obj, Json, JsonObject};
use crate::model::NodeResult;
use crate::nodes::text::bare_table_name;
use crate::nodes::tables::rows_of;
use crate::nodes::{config_field, get_node_config};
use crate::tables::{PackedTable, RowCell, SchemaVersion, SynthCell, TableEntry};
use crate::taint::{select_entries, ResultTaint};
use crate::type_to_buffer::type_to_buffer;

type Outcome = Result<NodeResult<FlowData>, String>;

fn fail(message: &str) -> Outcome {
    Ok(NodeResult::failure(message))
}

fn input_tables(call: &NodeCall<'_, FlowData>) -> Option<Arc<TableSelectionData>> {
    match call.input.one() {
        Some(FlowData::Tables(data)) => Some(Arc::clone(data)),
        _ => None,
    }
}

fn parsed_config(call: &NodeCall<'_, FlowData>) -> Option<Json> {
    get_node_config(call.config, call.text_value).filter(Json::is_truthy)
}

fn string_field(parsed: &Option<Json>, key: &str) -> String {
    match config_field(parsed, key) {
        Some(value) if value.is_truthy() => value.to_js_string(),
        _ => String::new(),
    }
}

fn string_list(parsed: &Option<Json>, key: &str) -> Vec<String> {
    match config_field(parsed, key) {
        Some(Json::Arr(items)) => items.iter().map(Json::to_js_string).collect(),
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Schema and cell construction

fn text(value: &str) -> Json {
    Json::Str(value.to_string())
}

/// `tableSchema.fields` as the request carried them (each field is the JS object).
pub(crate) fn schema_fields(table: &PackedTable) -> Vec<Json> {
    table.table_schema.as_ref().and_then(|schema| schema.json.get("fields")).and_then(Json::as_arr).cloned().unwrap_or_default()
}

fn schema_version_json(table: &PackedTable) -> Json {
    match table.table_schema.as_ref().and_then(|schema| schema.json.get("version")) {
        Some(Json::Null) | None => Json::Num(1.0),
        Some(version) => version.clone(),
    }
}

fn field_string(field: &Json, key: &str) -> String {
    field.get(key).map(Json::to_js_string).unwrap_or_default()
}

/// `{...field, name, description, ca_order}`: the keys that already exist keep their place.
fn derived_field(field: &Json, name: &str, description: &str, ca_order: f64) -> Json {
    let mut object = field.as_obj().cloned().unwrap_or_default();
    object.insert("name", text(name));
    object.insert("description", text(description));
    object.insert("ca_order", Json::Num(ca_order));
    Json::Obj(object)
}

/// A field written as the nodes' literals do (`is_key` false unless the cell says so).
fn literal_field(name: &str, field_type: Option<Json>, is_key: bool, description: &str, ca_order: f64) -> Json {
    let mut object = JsonObject::new();
    object.insert("name", text(name));
    if let Some(field_type) = field_type {
        object.insert("field_type", field_type);
    }
    object.insert("is_key", Json::Bool(is_key));
    object.insert("default_value", text(""));
    object.insert("is_filename", Json::Bool(false));
    object.insert("is_reference", Json::Arr(Vec::new()));
    object.insert("description", text(description));
    object.insert("ca_order", Json::Num(ca_order));
    object.insert("is_bitwise", Json::Num(0.0));
    object.insert("enum_values", Json::Obj(JsonObject::new()));
    Json::Obj(object)
}

/// A field for the cell as it stands in the first output row (`name`, `cell.type`, `cell.isKey || false`).
fn field_for_cell(cell: &SynthCell, description: &str, ca_order: f64) -> Json {
    let is_key = cell.0.get("isKey").is_some_and(Json::is_truthy);
    literal_field(cell.name(), cell.0.get("type").cloned(), is_key, description, ca_order)
}

pub(crate) fn schema_of(json: Json) -> Option<Arc<SchemaVersion>> {
    let parsed = DbVersion::from_json(&json.to_json_string()).ok()?;
    Some(Arc::new(SchemaVersion { json, parsed }))
}

pub(crate) fn schema_with(version: Json, fields: Vec<Json>) -> Option<Arc<SchemaVersion>> {
    schema_of(obj([("version", version), ("fields", Json::Arr(fields))]))
}

/// `{...tableSchema, fields}`.
pub(crate) fn schema_spread(table: &PackedTable, fields: Vec<Json>) -> Option<Arc<SchemaVersion>> {
    let mut object = table.table_schema.as_ref().and_then(|schema| schema.json.as_obj().cloned()).unwrap_or_default();
    object.insert("fields", Json::Arr(fields));
    schema_of(Json::Obj(object))
}

/// A table entry named `name` (no `db\` prefix) over a hand-built copy of `source`'s table.
fn built_entry(source: &TableEntry, name: &str, schema: Option<Arc<SchemaVersion>>, cells: Vec<SynthCell>) -> Arc<TableEntry> {
    let mut table = source.table.with_synthetic_cells(schema, cells);
    table.name = format!("db\\{name}");
    Arc::new(TableEntry {
        name: name.to_string(),
        file_name: name.to_string(),
        source_name: source.source_name.clone(),
        source_path: source.source_path.clone(),
        table: Arc::new(table),
        adjusted: None,
        output: None,
    })
}

fn tables_result(tables: Vec<Arc<TableEntry>>, source_files: Vec<Json>) -> NodeResult<FlowData> {
    NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData { tables, source_files }))))
}

fn source_file_json(entry: &TableEntry) -> Json {
    obj([("name", text(&entry.source_name)), ("path", text(&entry.source_path))])
}

fn utf8_length(value: &str) -> f64 {
    value.len() as f64
}

/// `buildFieldValues` of `src/utility/dbRowCells.ts`.
fn build_field_values(field_type: &str, value: &Json) -> Json {
    let field = |ty: &str, val: Json| obj([("type", text(ty)), ("val", val)]);
    let number = || Json::Num(to_number(Some(value)));
    Json::Arr(match field_type {
        "Boolean" => vec![field("UInt8", Json::Num(if value.is_truthy() { 1.0 } else { 0.0 }))],
        "StringU16" => vec![field("String", text(&value.to_js_string()))],
        "StringU8" => {
            let string = value.to_js_string();
            vec![field("Int16", Json::Num(utf8_length(&string))), field("String", text(&string))]
        }
        "OptionalStringU8" => {
            let string = value.to_js_string();
            if string.is_empty() {
                vec![field("Int8", Json::Num(0.0))]
            } else {
                vec![field("Int8", Json::Num(1.0)), field("Int16", Json::Num(utf8_length(&string))), field("String", text(&string))]
            }
        }
        "F32" => vec![field("F32", number())],
        "I32" | "ColourRGB" => vec![field("I32", number())],
        "I16" => vec![field("I16", number())],
        "F64" => vec![field("F64", number())],
        "I64" => vec![field("I64", number())],
        _ => vec![field("String", text(&value.to_js_string()))],
    })
}

/// `buildDefaultCellValue`.
fn default_cell(name: &str, field_type: &str, default_value: &str, is_key: bool) -> SynthCell {
    let cell = |resolved: String, fields: Json| {
        SynthCell(obj([
            ("name", text(name)),
            ("type", text(field_type)),
            ("isKey", Json::Bool(is_key)),
            ("resolvedKeyValue", Json::Str(resolved)),
            ("fields", fields),
        ]))
    };
    match field_type {
        "Boolean" => {
            let normalized = crate::js_coerce::js_trim(default_value).to_lowercase();
            let value = ["1", "true", "yes"].contains(&normalized.as_str());
            cell(if value { "1" } else { "0" }.to_string(), build_field_values(field_type, &Json::Bool(value)))
        }
        "OptionalStringU8" => {
            let value = if default_value == "0" { "" } else { default_value };
            cell(if value.is_empty() { "0".to_string() } else { value.to_string() }, build_field_values(field_type, &text(value)))
        }
        "I16" | "I32" | "I64" | "ColourRGB" | "F32" | "F64" => {
            let normalized = crate::js_coerce::js_trim(default_value);
            let parsed = if normalized.is_empty() { 0.0 } else { crate::js_coerce::string_to_number(normalized) };
            let value = if parsed.is_finite() { parsed } else { 0.0 };
            let resolved = if !normalized.is_empty() && parsed.is_finite() { normalized.to_string() } else { "0".to_string() };
            cell(resolved, build_field_values(field_type, &Json::Num(value)))
        }
        _ => cell(default_value.to_string(), build_field_values(field_type, &text(default_value))),
    }
}

/// `getJoinSchemaFields(tables, rows)`: the most complete schema first, then fields only another version (or an
/// already-built row) has.
fn join_schema_fields(schemas: &[Vec<Json>], rows: &[Vec<SynthCell>]) -> Vec<Json> {
    let non_empty: Vec<&Vec<Json>> = schemas.iter().filter(|fields| !fields.is_empty()).collect();
    let mut preferred: &[Json] = &[];
    for fields in &non_empty {
        if fields.len() > preferred.len() {
            preferred = fields;
        }
    }
    let mut out: Vec<Json> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut add = |field: &Json| {
        let name = field_string(field, "name");
        if name.is_empty() || !seen.insert(name) {
            return;
        }
        out.push(field.clone());
    };
    for field in preferred {
        add(field);
    }
    for fields in &non_empty {
        for field in fields.iter() {
            add(field);
        }
    }
    for row in rows {
        for cell in row {
            if cell.name().is_empty() {
                continue;
            }
            let is_key = cell.0.get("isKey").is_some_and(Json::is_truthy);
            add(&literal_field(cell.name(), cell.0.get("type").cloned(), is_key, "Joined column", -1.0));
        }
    }
    out
}

/// `normalizeRowsForJoinSchema`.
fn normalize_rows(rows: Vec<Vec<SynthCell>>, row_schema: &[Json], join: &[Json]) -> Vec<Vec<SynthCell>> {
    if join.is_empty() {
        return rows;
    }
    let template: Vec<SynthCell> = join
        .iter()
        .map(|field| default_cell(&field_string(field, "name"), &field_string(field, "field_type"), &field_string(field, "default_value"), field.get("is_key").is_some_and(Json::is_truthy)))
        .collect();
    rows.into_iter()
        .map(|row| {
            let mut by_name: HashMap<String, &SynthCell> = HashMap::new();
            for (index, cell) in row.iter().enumerate() {
                let mut name = cell.name().to_string();
                if name.is_empty() {
                    name = row_schema.get(index).map(|field| field_string(field, "name")).unwrap_or_default();
                }
                if !name.is_empty() {
                    by_name.entry(name).or_insert(cell);
                }
            }
            join.iter()
                .enumerate()
                .map(|(index, field)| {
                    let name = field_string(field, "name");
                    match by_name.get(&name) {
                        Some(cell) => cell.renamed(&name),
                        None => template[index].renamed(&name),
                    }
                })
                .collect()
        })
        .collect()
}

fn prefixed(row: &[SynthCell], prefix: &str) -> Vec<SynthCell> {
    row.iter().map(|cell| cell.renamed(&format!("{prefix}_{}", cell.name()))).collect()
}

fn join_row(table: &Arc<PackedTable>, cells: Vec<RowCell>) -> Arc<JoinRow> {
    Arc::new(JoinRow { table: Arc::clone(table), cells })
}

fn row_synth(row: &JoinRow) -> Vec<SynthCell> {
    row.table.synth_row(&row.cells)
}

fn find_in_row<'a>(row: &'a JoinRow, name: &str) -> Option<&'a RowCell> {
    row.table.find_cell(&row.cells, name)
}

// ---------------------------------------------------------------------------------------------------------------
// indextable

/// `executeIndexTableNode`.
pub fn index_table(call: &mut NodeCall<'_, FlowData>) -> Outcome {
    let Some(input) = input_tables(call) else { return fail("Invalid input: Expected TableSelection data") };
    let Some(parsed) = parsed_config(call).map(Some) else { return fail("Invalid index configuration") };
    let index_columns = string_list(&parsed, "indexColumns");
    if index_columns.is_empty() {
        return fail("No index columns specified");
    }
    if input.tables.is_empty() {
        return fail("No tables in input data");
    }
    let source_table = Arc::clone(&input.tables[0]);
    let mut map: Vec<(String, Vec<Arc<JoinRow>>)> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for entry in &input.tables {
        if !entry.table.has_schema_rows() {
            continue;
        }
        let rows = rows_of(call.scope, &entry.table).to_vec();
        for cells in rows {
            let mut parts = Vec::new();
            let mut all_found = true;
            for column in &index_columns {
                let Some(cell) = entry.table.find_cell(&cells, column) else {
                    all_found = false;
                    break;
                };
                parts.push(entry.table.key_text(cell));
            }
            if !all_found {
                continue;
            }
            let key = parts.join("|");
            let slot = *at.entry(key.clone()).or_insert_with(|| {
                map.push((key, Vec::new()));
                map.len() - 1
            });
            map[slot].1.push(join_row(&entry.table, cells));
        }
    }
    let table_name = source_table.name.clone();
    Ok(NodeResult::ok(Some(FlowData::Indexed(Arc::new(IndexedData { index_columns, index_map: map, source_table, table_name })))))
}

// ---------------------------------------------------------------------------------------------------------------
// lookup

/// What the lookup joins against.
struct Right {
    map: Vec<(String, Vec<Arc<JoinRow>>)>,
    source_table: Arc<TableEntry>,
    table_name: String,
    /// `crossJoinRightSchemaFields`, set only for a table selection joined across.
    cross_schema: Option<Vec<Json>>,
}

fn cross_rows(rows: &[Arc<JoinRow>]) -> Vec<Vec<SynthCell>> {
    rows.iter().map(|row| row_synth(row)).collect()
}

/// `executeLookupNode`.
pub fn lookup(call: &mut NodeCall<'_, FlowData>) -> Outcome {
    let parsed = parsed_config(call).map(Some);
    let Some(parsed) = parsed else { return fail("Invalid lookup configuration") };
    let lookup_column = string_field(&parsed, "lookupColumn");
    let join_type = match string_field(&parsed, "joinType") {
        value if value.is_empty() => "inner".to_string(),
        value => value,
    };
    let index_columns = string_list(&parsed, "indexColumns");
    let index_join_column = string_field(&parsed, "indexJoinColumn");
    if join_type != "cross" && lookup_column.is_empty() {
        return fail("No lookup column specified");
    }
    let crate::model::InputData::List(items) = call.input else {
        return fail("Invalid input: Expected array with 2 inputs [source, index]");
    };
    if items.len() != 2 {
        return fail("Invalid input: Expected array with 2 inputs [source, index]");
    }
    let Some(FlowData::Tables(source_data)) = items[0].clone() else { return fail("Invalid source input: Expected TableSelection data") };
    let Some(right_input) = items[1].clone() else { return Err("Cannot read properties of undefined (reading 'type')".into()) };

    let right = match &right_input {
        FlowData::Indexed(indexed) => Right {
            map: indexed.index_map.iter().map(|(key, rows)| (key.clone(), rows.clone())).collect(),
            source_table: Arc::clone(&indexed.source_table),
            table_name: indexed.table_name.clone(),
            cross_schema: None,
        },
        FlowData::Tables(right_tables) if join_type == "cross" => {
            let schemas: Vec<Vec<Json>> = right_tables.tables.iter().map(|entry| schema_fields(&entry.table)).collect();
            let cross_schema = join_schema_fields(&schemas, &[]);
            let mut all_rows: Vec<Arc<JoinRow>> = Vec::new();
            let mut right_table: Option<Arc<TableEntry>> = None;
            for entry in &right_tables.tables {
                if !entry.table.has_schema_rows() {
                    continue;
                }
                let rows = rows_of(call.scope, &entry.table).to_vec();
                if right_table.is_none() {
                    right_table = Some(Arc::clone(entry));
                }
                let row_schema = schema_fields(&entry.table);
                let synth: Vec<Vec<SynthCell>> = rows.iter().map(|cells| entry.table.synth_row(cells)).collect();
                let normalized = if cross_schema.is_empty() { synth } else { normalize_rows(synth, &row_schema, &cross_schema) };
                for cells in normalized {
                    all_rows.push(Arc::new(JoinRow { table: Arc::clone(&entry.table), cells: cells.into_iter().map(RowCell::Synth).collect() }));
                }
            }
            let Some(right_table) = right_table else { return fail("No tables in index data") };
            Right { map: vec![("__cross_join__".to_string(), all_rows)], table_name: right_table.name.clone(), source_table: right_table, cross_schema: Some(cross_schema) }
        }
        FlowData::Tables(right_tables) => {
            let columns: Vec<String> = if !index_join_column.is_empty() {
                vec![index_join_column.clone()]
            } else if !index_columns.is_empty() {
                index_columns.clone()
            } else {
                vec![lookup_column.clone()]
            };
            let mut map: Vec<(String, Vec<Arc<JoinRow>>)> = Vec::new();
            let mut at: HashMap<String, usize> = HashMap::new();
            let mut right_table: Option<Arc<TableEntry>> = right_tables.tables.first().cloned();
            for entry in &right_tables.tables {
                if !entry.table.has_schema_rows() {
                    continue;
                }
                let rows = rows_of(call.scope, &entry.table).to_vec();
                let positions: Vec<Option<usize>> = columns.iter().map(|column| entry.table.column_index(column)).collect();
                if positions.iter().any(Option::is_none) {
                    continue;
                }
                if right_table.is_none() {
                    right_table = Some(Arc::clone(entry));
                }
                for cells in rows {
                    let mut parts = Vec::new();
                    for position in positions.iter().flatten() {
                        let Some(cell) = cells.get(*position) else { continue };
                        parts.push(entry.table.key_text(cell));
                    }
                    let key = parts.join("||");
                    let slot = *at.entry(key.clone()).or_insert_with(|| {
                        map.push((key, Vec::new()));
                        map.len() - 1
                    });
                    map[slot].1.push(join_row(&entry.table, cells));
                }
            }
            let Some(right_table) = right_table else { return fail("No tables in index data") };
            Right { map, table_name: right_table.name.clone(), source_table: right_table, cross_schema: None }
        }
        _ => return fail("Invalid index input: Expected IndexedTable or TableSelection data"),
    };

    if source_data.tables.is_empty() {
        return fail("No tables in source data");
    }
    let source_table = Arc::clone(&source_data.tables[0]);
    let mut cross_source: Vec<(Vec<Vec<SynthCell>>, Vec<Json>)> = Vec::new();
    let mut source_rows: Vec<(Arc<JoinRow>, usize)> = Vec::new();
    for entry in &source_data.tables {
        if !entry.table.has_schema_rows() {
            continue;
        }
        let rows = rows_of(call.scope, &entry.table).to_vec();
        if join_type == "cross" {
            cross_source.push((rows.iter().map(|cells| entry.table.synth_row(cells)).collect(), schema_fields(&entry.table)));
            continue;
        }
        let Some(index) = entry.table.column_index(&lookup_column) else { continue };
        for cells in rows {
            source_rows.push((join_row(&entry.table, cells), index));
        }
    }
    let source_name = bare_table_name(&source_table.name);
    let lookup_name = bare_table_name(&right.table_name);
    let version = schema_version_json(&source_table.table);
    let matches_of = |key: &str| -> Vec<Arc<JoinRow>> { right.map.iter().find(|(candidate, _)| candidate == key).map(|(_, rows)| rows.clone()).unwrap_or_default() };

    if join_type == "cross" {
        let schemas: Vec<Vec<Json>> = source_data.tables.iter().map(|entry| schema_fields(&entry.table)).collect();
        let source_schema = join_schema_fields(&schemas, &[]);
        let mut source_normalized: Vec<Vec<SynthCell>> = Vec::new();
        for (rows, row_schema) in cross_source {
            source_normalized.extend(if source_schema.is_empty() { rows } else { normalize_rows(rows, &row_schema, &source_schema) });
        }
        let all_right: Vec<Arc<JoinRow>> = right.map.iter().flat_map(|(_, rows)| rows.iter().cloned()).collect();
        let right_synth = cross_rows(&all_right);
        let right_schema = match &right.cross_schema {
            Some(schema) => schema.clone(),
            None => join_schema_fields(&[schema_fields(&right.source_table.table)], &right_synth),
        };
        let right_row_schema = if right.source_table.table.table_schema.is_some() { schema_fields(&right.source_table.table) } else { right_schema.clone() };
        let right_normalized = if right.cross_schema.is_some() || right_schema.is_empty() {
            right_synth
        } else {
            normalize_rows(right_synth, &right_row_schema, &right_schema)
        };
        let mut cells: Vec<SynthCell> = Vec::new();
        for source_row in &source_normalized {
            for right_row in &right_normalized {
                cells.extend(prefixed(source_row, &source_name));
                cells.extend(prefixed(right_row, &lookup_name));
            }
        }
        let mut fields: Vec<Json> =
            source_schema.iter().map(|field| derived_field(field, &format!("{source_name}_{}", field_string(field, "name")), "Source column from cross join", -1.0)).collect();
        fields.extend(right_schema.iter().map(|field| derived_field(field, &format!("{lookup_name}_{}", field_string(field, "name")), "Indexed column from cross join", -1.0)));
        let name = format!("{source_name}_cross_{lookup_name}");
        let entry = built_entry(&source_table, &name, schema_with(version, fields), cells);
        return Ok(tables_result(vec![entry], source_data.source_files.clone()));
    }

    if join_type == "nested" {
        let mut rows = Vec::new();
        for (row, index) in &source_rows {
            let Some(cell) = row.cells.get(*index) else { continue };
            let key = row.table.key_text(cell);
            rows.push(NestedRow { source_row: Arc::clone(row), lookup_matches: matches_of(&key) });
        }
        return Ok(NodeResult::ok(Some(FlowData::Nested(Arc::new(NestedData { rows, source_table, lookup_table: Arc::clone(&right.source_table) })))));
    }

    let source_fields = schema_fields(&source_table.table);
    let indexed_fields = schema_fields(&right.source_table.table);
    let mut empty_template: Vec<SynthCell> = Vec::new();
    if join_type == "left" {
        for field in &indexed_fields {
            let field_type = field_string(field, "field_type");
            let bytes = type_to_buffer(&field_type, &text(""))?;
            let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            empty_template.push(SynthCell(obj([
                ("name", text(&format!("{lookup_name}_{}", field_string(field, "name")))),
                ("type", field.get("field_type").cloned().unwrap_or(Json::Null)),
                ("fields", Json::Arr(vec![obj([("type", text("Buffer")), ("val", obj([("$bytesHex", Json::Str(hex))]))])])),
                ("resolvedKeyValue", text("")),
                ("isKey", field.get("is_key").cloned().unwrap_or(Json::Null)),
            ])));
        }
    }
    let mut joined: Vec<SynthCell> = Vec::new();
    for (row, index) in &source_rows {
        let Some(cell) = row.cells.get(*index) else { continue };
        let key = row.table.key_text(cell);
        let matches = matches_of(&key);
        let source_cells = row_synth(row);
        if matches.is_empty() {
            if join_type == "left" {
                joined.extend(prefixed(&source_cells, &source_name));
                joined.extend(empty_template.iter().cloned());
            } else if join_type == "anti" {
                joined.extend(source_cells);
            }
        } else if join_type != "anti" {
            for matched in &matches {
                joined.extend(prefixed(&source_cells, &source_name));
                joined.extend(prefixed(&row_synth(matched), &lookup_name));
            }
        }
    }
    let fields: Vec<Json> = if join_type == "anti" {
        source_fields
    } else {
        let mut fields: Vec<Json> = source_fields
            .iter()
            .map(|field| derived_field(field, &format!("{source_name}_{}", field_string(field, "name")), &format!("Source column from {join_type} join"), -1.0))
            .collect();
        fields.extend(indexed_fields.iter().map(|field| derived_field(field, &format!("{lookup_name}_{}", field_string(field, "name")), &format!("Indexed column from {join_type} join"), -1.0)));
        fields
    };
    let name = if join_type == "anti" { format!("{source_name}_unmatched_{lookup_name}") } else { format!("{source_name}_joined_{lookup_name}") };
    let entry = built_entry(&source_table, &name, schema_with(version, fields), joined);
    Ok(tables_result(vec![entry], source_data.source_files.clone()))
}

// ---------------------------------------------------------------------------------------------------------------
// flattennested, extracttable

/// `executeFlattenNestedNode`.
pub fn flatten_nested(call: &mut NodeCall<'_, FlowData>) -> Outcome {
    let Some(FlowData::Nested(data)) = call.input.one().cloned() else { return fail("Invalid input: Expected NestedTableSelection data") };
    let source_name = bare_table_name(&data.source_table.name);
    let lookup_name = bare_table_name(&data.lookup_table.name);
    let mut flat: Vec<Vec<SynthCell>> = Vec::new();
    for nested in &data.rows {
        let source_cells = prefixed(&row_synth(&nested.source_row), &source_name);
        if nested.lookup_matches.is_empty() {
            flat.push(source_cells);
        } else {
            for matched in &nested.lookup_matches {
                let mut row = source_cells.clone();
                row.extend(prefixed(&row_synth(matched), &lookup_name));
                flat.push(row);
            }
        }
    }
    let fields: Vec<Json> = flat.first().map(|row| row.iter().map(|cell| field_for_cell(cell, "", 0.0)).collect()).unwrap_or_default();
    let name = format!("{source_name}_flattened_{lookup_name}");
    let schema = schema_spread(&data.source_table.table, fields);
    let entry = built_entry(&data.source_table, &name, schema, flat.into_iter().flatten().collect());
    Ok(tables_result(vec![entry], vec![source_file_json(&data.source_table)]))
}

/// `executeExtractTableNode`.
pub fn extract_table(call: &mut NodeCall<'_, FlowData>) -> Outcome {
    let Some(input) = input_tables(call) else { return fail("Invalid input: Expected TableSelection data") };
    let Some(parsed) = parsed_config(call).map(Some) else { return fail("Invalid extract configuration") };
    let prefix = string_field(&parsed, "tablePrefix");
    if prefix.is_empty() {
        return fail("No table prefix specified");
    }
    let Some(source) = input.tables.first() else { return fail("No tables in input data") };
    if !source.table.has_schema_rows() {
        return fail("Table has no schema data");
    }
    let rows = rows_of(call.scope, &source.table).to_vec();
    let mut extracted: Vec<Vec<SynthCell>> = Vec::new();
    for cells in &rows {
        let row: Vec<SynthCell> = source
            .table
            .synth_row(cells)
            .into_iter()
            .filter_map(|cell| cell.name().strip_prefix(prefix.as_str()).map(|rest| cell.renamed(rest)))
            .collect();
        if !row.is_empty() {
            extracted.push(row);
        }
    }
    let name = prefix.strip_suffix('_').unwrap_or(&prefix).to_string();
    let fields: Vec<Json> = extracted.first().map(|row| row.iter().map(|cell| field_for_cell(cell, "", 0.0)).collect()).unwrap_or_default();
    let schema = schema_spread(&source.table, fields);
    let entry = built_entry(source, &name, schema, extracted.into_iter().flatten().collect());
    Ok(tables_result(vec![entry], input.source_files.clone()))
}

// ---------------------------------------------------------------------------------------------------------------
// aggregatenested

fn apply_filter(row: &JoinRow, column: &str, operator: &str, value: &str) -> bool {
    if column.is_empty() {
        return true;
    }
    let Some(cell) = find_in_row(row, column) else { return false };
    let cell_value = row.table.key_text(cell);
    let (number, wanted) = (parse_float(&cell_value), parse_float(value));
    let numeric = !number.is_nan() && !wanted.is_nan();
    match operator {
        "equals" => if numeric { number == wanted } else { cell_value == value },
        "notEquals" => if numeric { number != wanted } else { cell_value != value },
        "greaterThan" => numeric && number > wanted,
        "lessThan" => numeric && number < wanted,
        "greaterThanOrEqual" => numeric && number >= wanted,
        "lessThanOrEqual" => numeric && number <= wanted,
        _ => true,
    }
}

/// `parseFloat(String(cell.resolvedKeyValue || "0"))`.
fn numeric_of(row: &JoinRow, cell: &RowCell) -> f64 {
    let key = row.table.key_text(cell);
    parse_float(if key.is_empty() { "0" } else { &key })
}

/// `executeAggregateNestedNode`.
pub fn aggregate_nested(call: &mut NodeCall<'_, FlowData>) -> Outcome {
    let Some(FlowData::Nested(data)) = call.input.one().cloned() else { return fail("Invalid input: Expected NestedTableSelection data") };
    let Some(parsed) = parsed_config(call).map(Some) else { return fail("Invalid aggregate configuration") };
    let column = string_field(&parsed, "aggregateColumn");
    let kind = match string_field(&parsed, "aggregateType") {
        value if value.is_empty() => "min".to_string(),
        value => value,
    };
    let filter_column = string_field(&parsed, "filterColumn");
    let operator = match string_field(&parsed, "filterOperator") {
        value if value.is_empty() => "equals".to_string(),
        value => value,
    };
    let filter_value = string_field(&parsed, "filterValue");
    if column.is_empty() && (kind == "min" || kind == "max") {
        return fail("No aggregate column specified");
    }
    let mut rows: Vec<NestedRow> = Vec::new();
    for nested in &data.rows {
        let matches: Vec<Arc<JoinRow>> = nested.lookup_matches.iter().filter(|row| apply_filter(row, &filter_column, &operator, &filter_value)).cloned().collect();
        if matches.is_empty() {
            continue;
        }
        if kind == "min" || kind == "max" {
            let mut selected: Option<(Arc<JoinRow>, f64)> = None;
            for row in &matches {
                let Some(cell) = find_in_row(row, &column) else { continue };
                let value = numeric_of(row, cell);
                if value.is_nan() {
                    continue;
                }
                match &selected {
                    None => selected = Some((Arc::clone(row), value)),
                    Some((_, current)) => {
                        if (kind == "min" && value < *current) || (kind == "max" && value > *current) {
                            selected = Some((Arc::clone(row), value));
                        }
                    }
                }
            }
            rows.push(NestedRow { source_row: Arc::clone(&nested.source_row), lookup_matches: selected.into_iter().map(|(row, _)| row).collect() });
        } else {
            let mut value = 0.0;
            if kind == "count" {
                value = matches.len() as f64;
            } else {
                let (mut sum, mut count) = (0.0, 0usize);
                for row in &matches {
                    let Some(cell) = find_in_row(row, &column) else { continue };
                    let number = numeric_of(row, cell);
                    if number.is_nan() {
                        continue;
                    }
                    sum += number;
                    count += 1;
                }
                if kind == "sum" {
                    value = sum;
                } else if kind == "avg" {
                    value = if count > 0 { sum / count as f64 } else { 0.0 };
                }
            }
            let number = Json::Num(value);
            let cell = SynthCell(obj([
                ("name", text(&format!("{column}_{kind}"))),
                ("resolvedKeyValue", Json::Str(number.to_js_string())),
                ("type", text("I32")),
                ("fields", Json::Arr(vec![obj([("type", text("I32")), ("val", number)])])),
                ("isKey", Json::Bool(false)),
            ]));
            let mut cells = nested.source_row.cells.clone();
            cells.push(RowCell::Synth(cell));
            rows.push(NestedRow { source_row: join_row(&nested.source_row.table, cells), lookup_matches: Vec::new() });
        }
    }
    Ok(NodeResult::ok(Some(FlowData::Nested(Arc::new(NestedData { rows, source_table: Arc::clone(&data.source_table), lookup_table: Arc::clone(&data.lookup_table) })))))
}

// ---------------------------------------------------------------------------------------------------------------
// groupby

/// `Math.max(...values)`.
fn js_max(values: &[f64]) -> f64 {
    values.iter().copied().fold(f64::NEG_INFINITY, |best, value| {
        if value > best || (value == 0.0 && best == 0.0 && best.is_sign_negative()) { value } else { best }
    })
}

/// `Math.min(...values)`.
fn js_min(values: &[f64]) -> f64 {
    values.iter().copied().fold(f64::INFINITY, |best, value| {
        if value < best || (value == 0.0 && best == 0.0 && value.is_sign_negative()) { value } else { best }
    })
}

/// `executeGroupByNode`.
pub fn group_by(call: &mut NodeCall<'_, FlowData>) -> Outcome {
    let Some(input) = input_tables(call) else { return fail("Invalid input: Expected TableSelection data") };
    let Some(parsed) = parsed_config(call).map(Some) else { return fail("Invalid group by configuration") };
    let group_columns = string_list(&parsed, "groupByColumns");
    let aggregations: Vec<Json> = match config_field(&parsed, "aggregations") {
        Some(Json::Arr(items)) => items.clone(),
        _ => Vec::new(),
    };
    if group_columns.is_empty() {
        return fail("No group by columns specified");
    }
    if aggregations.is_empty() {
        return fail("No aggregations specified");
    }
    let mut out: Vec<Arc<TableEntry>> = Vec::new();
    for entry in &input.tables {
        if !entry.table.has_schema_rows() {
            out.push(Arc::clone(entry));
            continue;
        }
        let table = &entry.table;
        let rows = rows_of(call.scope, table).to_vec();
        let mut groups: Vec<Vec<usize>> = Vec::new();
        let mut at: HashMap<String, usize> = HashMap::new();
        for (row_index, row) in rows.iter().enumerate() {
            let parts: Vec<String> = group_columns.iter().filter_map(|column| table.find_cell(row, column).map(|cell| table.key_text(cell))).collect();
            let slot = *at.entry(parts.join("||")).or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[slot].push(row_index);
        }
        let mut grouped: Vec<Vec<SynthCell>> = Vec::new();
        for group in &groups {
            let mut output: Vec<SynthCell> = Vec::new();
            let first_row = &rows[group[0]];
            for column in &group_columns {
                if let Some(index) = table.find_cell_index(first_row, column) {
                    output.push(table.cell_synth(&table.columns(), index, &first_row[index]));
                }
            }
            for aggregation in &aggregations {
                let operation = field_string(aggregation, "operation");
                let source = field_string(aggregation, "sourceColumn");
                let raw = |row: &Vec<RowCell>| -> Json {
                    match table.find_cell_index(row, &source) {
                        None => text(""),
                        Some(index) => match &row[index] {
                            RowCell::Synth(cell) => cell.0.get("resolvedKeyValue").cloned().unwrap_or(Json::Null),
                            typed => Json::Str(table.resolved(typed)),
                        },
                    }
                };
                let value: Json = match operation.as_str() {
                    "count" => Json::Num(group.len() as f64),
                    "first" => raw(first_row),
                    "last" => raw(&rows[group[group.len() - 1]]),
                    _ => {
                        let values: Vec<f64> = group
                            .iter()
                            .filter_map(|&row_index| {
                                let row = &rows[row_index];
                                let cell = table.find_cell(row, &source)?;
                                let key = table.key_text(cell);
                                let number = parse_float(if key.is_empty() { "0" } else { &key });
                                (!number.is_nan()).then_some(number)
                            })
                            .collect();
                        if values.is_empty() {
                            match aggregation.get("defaultValue") {
                                Some(Json::Null) | None => Json::Num(0.0),
                                Some(Json::Str(default)) if default.is_empty() => Json::Num(0.0),
                                Some(default) => {
                                    let default = default.to_js_string();
                                    let number = parse_float(&default);
                                    if number.is_nan() { Json::Str(default) } else { Json::Num(number) }
                                }
                            }
                        } else {
                            Json::Num(match operation.as_str() {
                                "max" => js_max(&values),
                                "min" => js_min(&values),
                                "sum" => values.iter().fold(0.0, |sum, value| sum + value),
                                "avg" => values.iter().fold(0.0, |sum, value| sum + value) / values.len() as f64,
                                _ => 0.0,
                            })
                        }
                    }
                };
                let is_number = matches!(value, Json::Num(_));
                let field = if is_number { obj([("type", text("I32")), ("val", value.clone())]) } else { obj([("type", text("StringU8")), ("val", Json::Str(value.to_js_string()))]) };
                output.push(SynthCell(obj([
                    ("name", aggregation.get("outputName").cloned().unwrap_or(Json::Null)),
                    ("resolvedKeyValue", value),
                    ("type", text(if is_number { "I32" } else { "StringU8" })),
                    ("fields", Json::Arr(vec![field])),
                    ("isKey", Json::Bool(false)),
                ])));
            }
            grouped.push(output);
        }
        let original = schema_fields(table);
        let mut fields: Vec<Json> = Vec::new();
        for column in &group_columns {
            if let Some(field) = original.iter().find(|field| field_string(field, "name") == *column) {
                fields.push(field.clone());
            } else if let Some(sample) = grouped.first().and_then(|row| row.iter().find(|cell| cell.name() == column)) {
                fields.push(field_for_cell(sample, &format!("Group by column: {column}"), -1.0));
            }
        }
        for aggregation in &aggregations {
            let operation = field_string(aggregation, "operation");
            let numeric = ["max", "min", "sum", "avg", "count"].contains(&operation.as_str());
            fields.push(literal_field(
                &field_string(aggregation, "outputName"),
                Some(text(if numeric { "I32" } else { "StringU8" })),
                false,
                &format!("Aggregated column from {operation}({})", field_string(aggregation, "sourceColumn")),
                -1.0,
            ));
        }
        let schema = schema_with(schema_version_json(table), fields);
        let mut built = table.with_synthetic_cells(schema, grouped.into_iter().flatten().collect());
        built.name = table.name.clone();
        out.push(Arc::new(TableEntry {
            name: entry.name.clone(),
            file_name: entry.file_name.clone(),
            source_name: entry.source_name.clone(),
            source_path: entry.source_path.clone(),
            table: Arc::new(built),
            adjusted: None,
            output: None,
        }));
    }
    Ok(tables_result(out, input.source_files.clone()))
}

// ---------------------------------------------------------------------------------------------------------------
// combinesametables

/// `a.localeCompare(b, undefined, { numeric: true })` for the version strings the warning lists: digit runs compare by
/// value, everything else through the collation of `whmm_core::collation` (exact for ASCII).
fn numeric_compare(a: &str, b: &str) -> std::cmp::Ordering {
    fn segments(text: &str) -> Vec<(bool, &str)> {
        let mut out = Vec::new();
        let mut start = 0;
        let mut digits = None;
        for (index, ch) in text.char_indices() {
            let is_digit = ch.is_ascii_digit();
            if digits != Some(is_digit) {
                if digits.is_some() {
                    out.push((digits == Some(true), &text[start..index]));
                }
                start = index;
                digits = Some(is_digit);
            }
        }
        if digits.is_some() {
            out.push((digits == Some(true), &text[start..]));
        }
        out
    }
    let (left, right) = (segments(a), segments(b));
    for (x, y) in left.iter().zip(&right) {
        let order = if x.0 && y.0 {
            let (xt, yt) = (x.1.trim_start_matches('0'), y.1.trim_start_matches('0'));
            xt.len().cmp(&yt.len()).then_with(|| xt.cmp(yt))
        } else {
            collation::compare(x.1, y.1)
        };
        if order != std::cmp::Ordering::Equal {
            return order;
        }
    }
    left.len().cmp(&right.len())
}

/// `executeCombineSameTablesNode`.
pub fn combine_same_tables(call: &mut NodeCall<'_, FlowData>) -> Outcome {
    let Some(input) = input_tables(call) else { return fail("Invalid input: Expected TableSelection data") };
    let mut combined: Vec<Arc<TableEntry>> = Vec::new();
    let mut combined_rows: Vec<Option<Vec<Vec<RowCell>>>> = Vec::new();
    let mut sources: Vec<Vec<usize>> = Vec::new();
    let mut group_slot: HashMap<String, usize> = HashMap::new();
    let mut versions_by_table: Vec<(String, Vec<String>)> = Vec::new();
    for (index, entry) in input.tables.iter().enumerate() {
        if !entry.table.has_schema_rows() {
            combined.push(Arc::clone(entry));
            combined_rows.push(None);
            sources.push(vec![index]);
            continue;
        }
        let bare = whmm_core::js::lower(&bare_table_name(&entry.name));
        let version = match entry.table.table_schema.as_ref().and_then(|schema| schema.json.get("version")) {
            Some(version) if !matches!(version, Json::Null) => version.to_js_string(),
            _ => entry.table.version.map(|version| version.to_string()).unwrap_or_default(),
        };
        match versions_by_table.iter_mut().find(|(name, _)| *name == bare) {
            Some((_, versions)) => {
                if !versions.contains(&version) {
                    versions.push(version.clone());
                }
            }
            None => versions_by_table.push((bare.clone(), vec![version.clone()])),
        }
        let key = format!("{bare}|{version}||");
        let rows = rows_of(call.scope, &entry.table).to_vec();
        if let Some(&slot) = group_slot.get(&key) {
            let target = combined_rows[slot].as_mut().expect("a combinable slot has rows");
            for cells in &rows {
                target.push(entry.table.synth_row(cells).into_iter().map(RowCell::Synth).collect());
            }
            sources[slot].push(index);
            continue;
        }
        group_slot.insert(key, combined.len());
        combined.push(Arc::clone(entry));
        combined_rows.push(Some(rows));
        sources.push(vec![index]);
    }
    for (slot, rows) in combined_rows.into_iter().enumerate() {
        if let Some(rows) = rows {
            let entry = &combined[slot];
            combined[slot] = Arc::new(TableEntry {
                name: entry.name.clone(),
                file_name: entry.file_name.clone(),
                source_name: entry.source_name.clone(),
                source_path: entry.source_path.clone(),
                table: Arc::new(entry.table.with_rows(Some(rows))),
                adjusted: None,
                output: None,
            });
        }
    }
    let warnings: Vec<String> = versions_by_table
        .into_iter()
        .filter(|(_, versions)| versions.len() > 1)
        .map(|(name, mut versions)| {
            versions.sort_by(|a, b| numeric_compare(a, b));
            let formatted = if versions.len() == 2 {
                versions.join(" and ")
            } else {
                format!("{}, and {}", versions[..versions.len() - 1].join(", "), versions[versions.len() - 1])
            };
            format!("{name} appears at versions {formatted}; only entries at the same version were combined")
        })
        .collect();
    let input_taint = call.scope.current_single_input().cloned();
    call.scope.set_narrowed_output(ResultTaint::data(select_entries(input_taint.as_ref(), input.tables.len(), &sources, true)), false);
    let mut result = tables_result(combined, input.source_files.clone());
    if !warnings.is_empty() {
        result.warnings = Some(warnings);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_max_and_min_follow_the_sign_of_zero() {
        assert!(js_max(&[-0.0, 0.0]).is_sign_positive());
        assert!(js_max(&[-0.0, -0.0]).is_sign_negative());
        assert!(js_min(&[0.0, -0.0]).is_sign_negative());
        assert!(js_min(&[0.0, 0.0]).is_sign_positive());
        assert_eq!(js_max(&[1.0, 3.0, 2.0]), 3.0);
        assert_eq!(js_min(&[1.0, 3.0, 2.0]), 1.0);
    }

    #[test]
    fn versions_sort_numerically() {
        let mut versions = vec!["10", "2", "1", "1.5"];
        versions.sort_by(|a, b| numeric_compare(a, b));
        assert_eq!(versions, vec!["1", "1.5", "2", "10"]);
        assert_eq!(numeric_compare("02", "2"), std::cmp::Ordering::Equal, "Node: \"02\".localeCompare(\"2\", undefined, {{numeric:true}}) is 0");
        assert_eq!(numeric_compare("1.10", "1.9"), std::cmp::Ordering::Greater);
    }

    #[test]
    fn default_cells_are_built_like_build_default_cell_value() {
        let cell = default_cell("n", "I32", " 5 ", true);
        assert_eq!(cell.0.to_json_string(), r#"{"name":"n","type":"I32","isKey":true,"resolvedKeyValue":"5","fields":[{"type":"I32","val":5}]}"#);
        let cell = default_cell("n", "I32", "abc", false);
        assert_eq!(cell.0.to_json_string(), r#"{"name":"n","type":"I32","isKey":false,"resolvedKeyValue":"0","fields":[{"type":"I32","val":0}]}"#);
        let cell = default_cell("b", "Boolean", "Yes", false);
        assert_eq!(cell.0.to_json_string(), r#"{"name":"b","type":"Boolean","isKey":false,"resolvedKeyValue":"1","fields":[{"type":"UInt8","val":1}]}"#);
        let cell = default_cell("s", "OptionalStringU8", "0", false);
        assert_eq!(cell.0.to_json_string(), r#"{"name":"s","type":"OptionalStringU8","isKey":false,"resolvedKeyValue":"0","fields":[{"type":"Int8","val":0}]}"#);
        let cell = default_cell("t", "StringU8", "é", false);
        assert_eq!(cell.0.to_json_string(), r#"{"name":"t","type":"StringU8","isKey":false,"resolvedKeyValue":"é","fields":[{"type":"Int16","val":2},{"type":"String","val":"é"}]}"#);
    }
}
