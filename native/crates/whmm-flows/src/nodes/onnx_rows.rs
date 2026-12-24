//! `src/nodeGraph/onnxRows.ts` for the ONNX node: the row index behind the join paths, and the application of a complete
//! prediction snapshot to copies of the root rows and of the linked rows they reach (cloned under new keys when more than
//! one root uses them), without touching what upstream nodes hold.
//!
//! Rows are addressed by `(table, row)` in the list of tables the index was built from. Cells written are the objects
//! `{...cell, resolvedKeyValue, fields}` of `parseEditedCellValue`; every cell of a copied row is a hand-built one.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use whmm_core::js::lower;

use crate::js_coerce::string_to_number;
use crate::json::{obj, Json};
use crate::nodes::nativepatch::hashing::sha256_hex;
use crate::nodes::onnx_flow::{combine_prediction, format_prediction, js_round, JoinStep, ModelDefinition, OutputBinding};
use crate::tables::{PackedTable, RowCell, SynthCell, TableEntry};

type Res<T> = Result<T, String>;

pub fn normalize_table_name(name: &str) -> String {
    let mut text = name;
    if name.len() >= 3 && name[..2].eq_ignore_ascii_case("db") && matches!(name.as_bytes()[2], b'\\' | b'/') {
        text = &name[3..];
    }
    let end = text.find(['\\', '/']).unwrap_or(text.len());
    lower(&text[..end])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowRef {
    pub table: usize,
    pub row: usize,
}

/// `chunkRows(tableData)`.
pub fn chunk_rows(entry: &TableEntry) -> &[Vec<RowCell>] {
    let table = &entry.table;
    match (&table.table_schema, &table.rows) {
        (Some(schema), Some(rows)) if !schema.parsed.fields.is_empty() => rows,
        _ => &[],
    }
}

/// `row.find(cell => cell.name === column)?.resolvedKeyValue` as text.
pub fn cell_text(table: &PackedTable, row: &[RowCell], column: &str) -> Option<String> {
    match table.find_cell(row, column)? {
        RowCell::Synth(cell) => cell.0.get("resolvedKeyValue").filter(|value| !matches!(value, Json::Null)).map(Json::to_js_string),
        typed => Some(table.resolved(typed)),
    }
}

/// `getKeyColumn`: the first `is_key` field of the table's own schema.
fn key_column(table: &PackedTable) -> Option<&str> {
    table.table_schema.as_ref().and_then(|schema| schema.parsed.fields.iter().find(|field| field.is_key)).map(|field| field.name.as_str())
}

fn row_key(table: &PackedTable, row: &[RowCell]) -> Option<String> {
    cell_text(table, row, key_column(table)?)
}

fn index_key(table_name: &str, column: &str, value: &str) -> String {
    format!("{}\0{}\0{}", normalize_table_name(table_name), column, value)
}

/// `makeRowIndexes`: `None` marks a reference two different rows answer to.
pub struct RowIndex {
    rows: HashMap<String, Option<RowRef>>,
}

impl RowIndex {
    pub fn build(tables: &[Arc<TableEntry>]) -> RowIndex {
        let mut rows: HashMap<String, Option<RowRef>> = HashMap::new();
        for (table_index, entry) in tables.iter().enumerate() {
            let table = &entry.table;
            for (row_index, row) in chunk_rows(entry).iter().enumerate() {
                for (cell_index, cell) in row.iter().enumerate() {
                    let name = table.cell_name(cell_index, cell);
                    let value = match cell {
                        RowCell::Synth(synth) => synth.0.get("resolvedKeyValue").filter(|value| value.is_truthy()).map(Json::to_js_string),
                        typed => Some(table.resolved(typed)).filter(|text| !text.is_empty()),
                    };
                    let Some(value) = value else { continue };
                    let key = index_key(&entry.name, name, &value);
                    match rows.get(&key).copied() {
                        Some(Some(existing)) => {
                            let existing_entry = &tables[existing.table];
                            if row_key(&existing_entry.table, &chunk_rows(existing_entry)[existing.row]) != row_key(table, row) {
                                rows.insert(key, None);
                            }
                        }
                        Some(None) => {}
                        None => {
                            rows.insert(key, Some(RowRef { table: table_index, row: row_index }));
                        }
                    }
                }
            }
        }
        RowIndex { rows }
    }

    fn get(&self, table: &str, column: &str, value: &str) -> Option<RowRef> {
        self.rows.get(&index_key(table, column, value)).copied().flatten()
    }
}

/// `createOnnxPathResolver` over `[...inputData.tables, ...linkedTableData]`.
pub struct PathResolver {
    pub tables: Vec<Arc<TableEntry>>,
    index: RowIndex,
}

impl PathResolver {
    pub fn new(input: &[Arc<TableEntry>], linked: &[Arc<TableEntry>]) -> PathResolver {
        let tables: Vec<Arc<TableEntry>> = input.iter().chain(linked.iter()).cloned().collect();
        let index = RowIndex::build(&tables);
        PathResolver { tables, index }
    }

    pub fn row(&self, at: RowRef) -> (&PackedTable, &[RowCell]) {
        let entry = &self.tables[at.table];
        let table: &PackedTable = &entry.table;
        let rows: &[Vec<RowCell>] = table.rows.as_deref().unwrap_or(&[]);
        (table, &rows[at.row])
    }

    /// `resolvePath(path, rootRow)`.
    pub fn resolve(&self, path: &[JoinStep], root: RowRef) -> Option<RowRef> {
        let mut current = root;
        for step in path {
            let (table, row) = self.row(current);
            let reference = cell_text(table, row, &step.column).filter(|text| !text.is_empty())?;
            current = self.index.get(&step.target_table, &step.target_column, &reference)?;
        }
        Some(current)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Writing

struct IntegerBounds {
    min: f64,
    max: f64,
}

fn integer_bounds(field_type: &str) -> Option<IntegerBounds> {
    match field_type {
        "I16" => Some(IntegerBounds { min: -32768.0, max: 32767.0 }),
        "I32" => Some(IntegerBounds { min: -2147483648.0, max: 2147483647.0 }),
        // 2^63 - 1 is not a double: the comparison below is `>=` 2^63 for it.
        "I64" => Some(IntegerBounds { min: -9223372036854775808.0, max: 9223372036854775808.0 }),
        "Boolean" => Some(IntegerBounds { min: 0.0, max: 1.0 }),
        _ => None,
    }
}

/// `BigInt(value).toString()` of an integral double, exactly.
fn integer_text(value: f64) -> String {
    if value.abs() < 1e15 {
        return format!("{}", value as i64);
    }
    let bits = value.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let mantissa = (bits & 0xf_ffff_ffff_ffff) | (1u64 << 52);
    let shift = exponent - 1075;
    // Decimal digits of mantissa * 2^shift (shift >= 0 here: the value is integral and above 2^50).
    let mut digits: Vec<u32> = Vec::new();
    let mut number = mantissa;
    while number > 0 {
        digits.push((number % 10) as u32);
        number /= 10;
    }
    for _ in 0..shift.max(0) {
        let mut carry = 0u32;
        for digit in digits.iter_mut() {
            let doubled = *digit * 2 + carry;
            *digit = doubled % 10;
            carry = doubled / 10;
        }
        if carry > 0 {
            digits.push(carry);
        }
    }
    let text: String = digits.iter().rev().map(|digit| char::from(b'0' + *digit as u8)).collect();
    if value < 0.0 { format!("-{text}") } else { text }
}

/// `validateStoredNumber`.
fn validate_stored_number(value: f64, field_type: &str) -> Res<()> {
    if !value.is_finite() {
        return Err("ONNX output is not finite".to_string());
    }
    if let Some(bounds) = integer_bounds(field_type) {
        if field_type == "I64" && !(value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0) {
            return Err(format!("I64 output {} is outside the exact integer range supported by JavaScript", Json::Num(value).to_js_string()));
        }
        let rounded = js_round(value);
        let too_large = if field_type == "I64" { rounded >= bounds.max } else { rounded > bounds.max };
        if rounded < bounds.min || too_large {
            return Err(format!("{field_type} output {} is out of range", integer_text(rounded)));
        }
    } else if field_type == "F32" && !(value as f32).is_finite() {
        return Err(format!("F32 output {} is out of range", Json::Num(value).to_js_string()));
    } else if field_type != "F32" && field_type != "F64" {
        return Err(format!("Cannot write ONNX prediction to {field_type}"));
    }
    Ok(())
}

fn field(kind: &str, value: Json) -> Json {
    obj([("type", Json::Str(kind.to_string())), ("val", value)])
}

fn utf8_length(value: &str) -> f64 {
    value.len() as f64
}

/// `parseEditedCellValue(fieldType, value)` for a string value: `(resolvedKeyValue, fields)`.
pub fn parse_edited_cell_value(field_type: &str, value: &str) -> Option<(String, Json)> {
    let number = |text: &str| Json::Num(string_to_number(text));
    match field_type {
        "Boolean" => {
            let normalized = lower(crate::js_coerce::js_trim(value));
            let flag = match normalized.as_str() {
                "1" | "true" | "yes" => true,
                "0" | "false" | "no" => false,
                _ => return None,
            };
            Some((if flag { "1" } else { "0" }.to_string(), Json::Arr(vec![field("UInt8", Json::Num(if flag { 1.0 } else { 0.0 }))])))
        }
        "StringU16" => Some((value.to_string(), Json::Arr(vec![field("String", Json::Str(value.to_string()))]))),
        "StringU8" => Some((value.to_string(), Json::Arr(vec![field("Int16", Json::Num(utf8_length(value))), field("String", Json::Str(value.to_string()))]))),
        "OptionalStringU8" => {
            let resolved = if value.is_empty() { "0".to_string() } else { value.to_string() };
            let fields = if value.is_empty() {
                vec![field("Int8", Json::Num(0.0))]
            } else {
                vec![field("Int8", Json::Num(1.0)), field("Int16", Json::Num(utf8_length(value))), field("String", Json::Str(value.to_string()))]
            };
            Some((resolved, Json::Arr(fields)))
        }
        "I16" | "I32" | "I64" | "ColourRGB" => {
            let normalized = crate::js_coerce::js_trim(value);
            let digits = normalized.strip_prefix('-').unwrap_or(normalized);
            if digits.is_empty() || !digits.chars().all(|ch| ch.is_ascii_digit()) {
                return None;
            }
            let kind = match field_type {
                "I16" => "I16",
                "I64" => "I64",
                _ => "I32",
            };
            Some((normalized.to_string(), Json::Arr(vec![field(kind, number(normalized))])))
        }
        "F32" | "F64" => {
            let normalized = crate::js_coerce::js_trim(value);
            if normalized.is_empty() {
                return None;
            }
            let parsed = string_to_number(normalized);
            if !parsed.is_finite() {
                return None;
            }
            Some((normalized.to_string(), Json::Arr(vec![field(field_type, Json::Num(parsed))])))
        }
        _ => None,
    }
}

/// `setCellValue(row, schemaFields, column, value)` on a copied row of hand-built cells.
fn set_cell_value(row: &mut [Json], schema_fields: &[(String, String)], column: &str, value: &str) -> Res<()> {
    let field_type = schema_fields.iter().find(|(name, _)| name == column).map(|(_, kind)| kind.as_str());
    let cell_index = row.iter().position(|cell| cell.get("name").and_then(Json::as_str) == Some(column));
    let (Some(field_type), Some(cell_index)) = (field_type, cell_index) else { return Err(format!("Missing column '{column}' while writing ONNX output")) };
    let Some((resolved, fields)) = parse_edited_cell_value(field_type, value) else {
        return Err(format!("Could not encode '{value}' as {field_type} in '{column}'"));
    };
    if let Json::Obj(object) = &mut row[cell_index] {
        object.insert("resolvedKeyValue", Json::Str(resolved));
        object.insert("fields", fields);
    }
    Ok(())
}

fn schema_fields_of(table: &PackedTable) -> Vec<(String, String)> {
    table.table_schema.as_ref().map(|schema| schema.parsed.fields.iter().map(|field| (field.name.clone(), field.field_type.name().to_string())).collect()).unwrap_or_default()
}

fn json_cells(table: &PackedTable, row: &[RowCell]) -> Vec<Json> {
    table.synth_row(row).into_iter().map(|cell| cell.0).collect()
}

fn utf8_prefix(value: &str, max_bytes: usize) -> String {
    let mut result = String::new();
    for ch in value.chars() {
        if result.len() + ch.len_utf8() > max_bytes {
            break;
        }
        result.push(ch);
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn create_clone_key(
    table_name: &str,
    original_key: &str,
    root_key: &str,
    path_signature: &str,
    field_name_type: &str,
    keys_by_table: &mut HashMap<String, HashSet<String>>,
    next_numeric_key: &mut HashMap<String, i128>,
    clone_identity: &str,
) -> Res<String> {
    let table_key = normalize_table_name(table_name);
    keys_by_table.entry(table_key.clone()).or_default();
    if let Some(bounds) = integer_bounds(field_name_type) {
        let (min, max) = (bounds.min as i128, if field_name_type == "I64" { i64::MAX as i128 } else { bounds.max as i128 });
        let used = keys_by_table.get_mut(&table_key).unwrap();
        let mut candidate = match next_numeric_key.get(&table_key) {
            Some(candidate) => *candidate,
            None => {
                let mut maximum: i128 = 0;
                for value in used.iter() {
                    let digits = value.strip_prefix('-').unwrap_or(value);
                    if digits.is_empty() || !digits.chars().all(|ch| ch.is_ascii_digit()) {
                        continue;
                    }
                    if let Ok(parsed) = value.parse::<i128>() {
                        if parsed > maximum {
                            maximum = parsed;
                        }
                    }
                }
                maximum + 1
            }
        };
        while used.contains(&candidate.to_string()) && candidate <= max {
            candidate += 1;
        }
        if candidate < min || candidate > max {
            return Err(format!("No collision-free {field_name_type} key remains in {table_name}"));
        }
        next_numeric_key.insert(table_key, candidate + 1);
        used.insert(candidate.to_string());
        return Ok(candidate.to_string());
    }
    if !matches!(field_name_type, "StringU8" | "StringU16" | "OptionalStringU8") {
        return Err(format!("Cannot generate a linked-row key for {field_name_type} in {table_name}"));
    }
    let max_bytes: usize = if field_name_type == "StringU16" { 65535 } else { 255 };
    let identity = Json::Arr(vec![
        Json::Str(clone_identity.to_string()),
        Json::Str(table_key.clone()),
        Json::Str(original_key.to_string()),
        Json::Str(root_key.to_string()),
        Json::Str(path_signature.to_string()),
    ])
    .to_json_string();
    let digest = sha256_hex(identity.as_bytes());
    let used = keys_by_table.get_mut(&table_key).unwrap();
    for attempt in 0..1000 {
        let attempt_suffix = if attempt == 0 { String::new() } else { format!("_{attempt}") };
        let suffix = format!("_whmm_{}{attempt_suffix}", &digest[..10]);
        let candidate = format!("{}{suffix}", utf8_prefix(original_key, max_bytes.saturating_sub(suffix.len())));
        if !used.contains(&candidate) {
            used.insert(candidate.clone());
            return Ok(candidate);
        }
    }
    Err(format!("Could not generate a unique string key in {table_name}"))
}

/// A cloned linked row: its table's slot in `linked_outputs` and its place there.
#[derive(Clone, Copy)]
struct CloneRef {
    slot: usize,
    row: usize,
}

pub struct ApplyRequest<'a> {
    pub input: &'a [Arc<TableEntry>],
    pub root_table_name: &'a str,
    pub models: &'a [ModelDefinition],
    pub bindings: &'a HashMap<String, OutputBinding>,
    pub predictions: &'a HashMap<String, Vec<f32>>,
    pub linked: &'a [Arc<TableEntry>],
    pub collision: &'a [Arc<TableEntry>],
    pub strength: f64,
    pub clone_identity: &'a str,
    pub reuse_existing_keys: bool,
}

/// `applyOnnxPredictions`: the output tables.
pub fn apply_predictions(request: &ApplyRequest<'_>) -> Res<Vec<Arc<TableEntry>>> {
    if request.input.is_empty() {
        return Ok(Vec::new());
    }
    let root_name = normalize_table_name(request.root_table_name);
    if !request.input.iter().any(|table| normalize_table_name(&table.name) == root_name) {
        return Err(format!("Input contains no rows for root table '{}'", request.root_table_name));
    }
    let tables: Vec<Arc<TableEntry>> = request.input.iter().chain(request.linked.iter()).cloned().collect();
    let index = RowIndex::build(&tables);
    let table_of = |at: usize| -> &PackedTable { &tables[at].table };
    let rows_of = |at: usize| -> &[Vec<RowCell>] { chunk_rows(&tables[at]) };

    // The root rows, in table order, and the copies of them that get written.
    let mut root_rows: Vec<RowRef> = Vec::new();
    let mut root_output: HashMap<usize, Vec<Vec<Json>>> = HashMap::new();
    let mut root_tables: Vec<usize> = Vec::new();
    for (table_index, entry) in request.input.iter().enumerate() {
        if normalize_table_name(&entry.name) != root_name {
            continue;
        }
        let rows = rows_of(table_index);
        root_output.insert(table_index, rows.iter().map(|row| json_cells(table_of(table_index), row)).collect());
        root_tables.push(table_index);
        for row_index in 0..rows.len() {
            root_rows.push(RowRef { table: table_index, row: row_index });
        }
    }
    if root_rows.is_empty() {
        return Err(format!("Input root table '{}' has no schema rows", request.root_table_name));
    }

    // Owners, not outputs: the roots whose paths reach a linked row.
    let mut row_owners: HashMap<String, i64> = HashMap::new();
    if request.reuse_existing_keys {
        let mut paths: Vec<(String, &Vec<JoinStep>)> = Vec::new();
        for model in request.models {
            if let Some(binding) = request.bindings.get(&model.key) {
                if binding.enabled && !binding.path.is_empty() {
                    let signature = path_json(&binding.path);
                    match paths.iter_mut().find(|(existing, _)| *existing == signature) {
                        Some(slot) => slot.1 = &binding.path,
                        None => paths.push((signature, &binding.path)),
                    }
                }
            }
        }
        for (root_index, root) in root_rows.iter().enumerate() {
            for (_, path) in &paths {
                let Some(chain) = resolve_chain(&tables, &index, path, *root) else { continue };
                for step_index in 1..chain.len() {
                    let reference = chain[step_index];
                    let key = cell_text(table_of(reference.table), &rows_of(reference.table)[reference.row], &path[step_index - 1].target_column);
                    let Some(key) = key else { continue };
                    let identity = format!("{}\0{}", normalize_table_name(&tables[reference.table].name), key);
                    let owner = row_owners.get(&identity).copied();
                    row_owners.insert(identity, if owner.is_none() || owner == Some(root_index as i64) { root_index as i64 } else { -1 });
                }
            }
        }
    }
    let mut reused_keys: Vec<(String, Vec<String>)> = Vec::new();

    let mut keys_by_table: HashMap<String, HashSet<String>> = HashMap::new();
    for entry in request.collision.iter().chain(request.input.iter()) {
        let Some(key_name) = key_column(&entry.table) else { continue };
        let values = keys_by_table.entry(normalize_table_name(&entry.name)).or_default();
        for row in chunk_rows(entry) {
            if let Some(value) = cell_text(&entry.table, row, key_name) {
                values.insert(value);
            }
        }
    }

    let mut clone_rows_by_root: HashMap<usize, Vec<(String, CloneRef)>> = HashMap::new();
    let mut linked_outputs: Vec<(usize, Vec<Vec<Json>>)> = Vec::new();
    let mut next_numeric_key: HashMap<String, i128> = HashMap::new();
    let mut destinations: HashSet<String> = HashSet::new();

    for model in request.models {
        let Some(binding) = request.bindings.get(&model.key).filter(|binding| binding.enabled) else { continue };
        let destination = format!("{}\0{}\0{}", normalize_table_name(&binding.table_name), binding.column, path_json(&binding.path));
        if !destinations.insert(destination) {
            return Err(format!("More than one enabled ONNX output targets {}.{}", binding.table_name, binding.column));
        }
        let model_predictions = request.predictions.get(&model.key);
        let Some(model_predictions) = model_predictions.filter(|predictions| predictions.len() == root_rows.len()) else {
            return Err(format!("Model '{}' did not produce one prediction per root row", model.key));
        };
        for (root_index, root_ref) in root_rows.iter().enumerate() {
            let Some(path_chain) = resolve_chain(&tables, &index, &binding.path, *root_ref) else { continue };
            let source_target = *path_chain.last().unwrap();
            let target_table = table_of(source_target.table);
            let Some(target_schema) = target_table.table_schema.as_ref() else { return Err(format!("Missing target schema for {}", binding.table_name)) };
            let Some(target_field) = target_schema.parsed.fields.iter().find(|field| field.name == binding.column) else {
                return Err(format!("Column '{}' does not exist in {}", binding.column, binding.table_name));
            };
            let target_type = target_field.field_type.name().to_string();
            let source_row = &rows_of(source_target.table)[source_target.row];
            let Some(original_text) = cell_text(target_table, source_row, &binding.column) else {
                return Err(format!("Target row lacks '{}' in {}", binding.column, binding.table_name));
            };
            let output_strength = match &binding.strength {
                None => request.strength,
                Some(value) => crate::js_coerce::to_number(Some(value)),
            };
            if !output_strength.is_finite() {
                return Err(format!("Output '{}' has a non-finite delta strength", model.key));
            }
            let prediction = f64::from(model_predictions[root_index]);
            let combined = combine_prediction(&original_text, if binding.round_prediction { js_round(prediction) } else { prediction }, binding.mode, output_strength)?;
            validate_stored_number(combined, &target_type)?;
            let formatted = format_prediction(combined, &target_type)?;
            if formatted == original_text {
                continue;
            }

            if binding.path.is_empty() {
                // The copy of the root row.
                let rows = root_output.get_mut(&root_ref.table).unwrap();
                set_cell_value(&mut rows[root_ref.row], &schema_fields_of(target_table), &binding.column, &formatted)?;
                continue;
            }
            let root_table = table_of(root_ref.table);
            let root_row = &rows_of(root_ref.table)[root_ref.row];
            let root_key = row_key(root_table, root_row).unwrap_or_else(|| root_ref.row.to_string());
            let clones = clone_rows_by_root.entry(root_index).or_default();
            // The row being written: the root's copy first, then each clone along the path.
            let mut parent: Option<CloneRef> = None;
            for step_index in 0..binding.path.len() {
                let step = &binding.path[step_index];
                let child_ref = path_chain[step_index + 1];
                let child_table = table_of(child_ref.table);
                let child_row = &rows_of(child_ref.table)[child_ref.row];
                let child_key_field = key_column(child_table);
                let source_key = cell_text(child_table, child_row, &step.target_column);
                let (Some(child_key_field), Some(source_key)) = (child_key_field.filter(|name| *name == step.target_column), source_key) else {
                    return Err(format!("Cannot safely clone {}: reference target '{}' is not its sole key", step.target_table, step.target_column));
                };
                let clone_identity = format!("{}\0{}", normalize_table_name(&tables[child_ref.table].name), source_key);
                let clone_at = match clones.iter().find(|(identity, _)| *identity == clone_identity) {
                    Some((_, found)) => *found,
                    None => {
                        let key_fields = child_table.table_schema.as_ref().map(|schema| schema.parsed.fields.iter().filter(|field| field.is_key).count()).unwrap_or(0);
                        if key_fields != 1 {
                            return Err(format!("Cannot safely clone {}: composite or missing primary key", step.target_table));
                        }
                        let signature = format!(
                            "{}|{}",
                            binding.path[..=step_index].iter().map(|edge| format!("{}.{}", edge.table_name, edge.column)).collect::<Vec<_>>().join(">"),
                            normalize_table_name(&tables[child_ref.table].name)
                        );
                        let reuse_key = request.reuse_existing_keys && row_owners.get(&clone_identity) == Some(&(root_index as i64));
                        let new_key = if reuse_key {
                            source_key.clone()
                        } else {
                            let key_type = child_table
                                .table_schema
                                .as_ref()
                                .and_then(|schema| schema.parsed.fields.iter().find(|field| field.name == child_key_field))
                                .map(|field| field.field_type.name().to_string())
                                .unwrap_or_default();
                            create_clone_key(&tables[child_ref.table].name, &source_key, &root_key, &signature, &key_type, &mut keys_by_table, &mut next_numeric_key, request.clone_identity)?
                        };
                        let mut cloned = json_cells(child_table, child_row);
                        set_cell_value(&mut cloned, &schema_fields_of(child_table), child_key_field, &new_key)?;
                        if reuse_key {
                            let table_name = normalize_table_name(&tables[child_ref.table].name);
                            match reused_keys.iter_mut().find(|(name, _)| *name == table_name) {
                                Some(slot) => {
                                    if !slot.1.contains(&source_key) {
                                        slot.1.push(source_key.clone());
                                    }
                                }
                                None => reused_keys.push((table_name, vec![source_key.clone()])),
                            }
                        }
                        let slot = match linked_outputs.iter().position(|(table, _)| *table == child_ref.table) {
                            Some(position) => position,
                            None => {
                                linked_outputs.push((child_ref.table, Vec::new()));
                                linked_outputs.len() - 1
                            }
                        };
                        linked_outputs[slot].1.push(cloned);
                        let created = CloneRef { slot, row: linked_outputs[slot].1.len() - 1 };
                        clones.push((clone_identity, created));
                        created
                    }
                };
                let key_value = linked_outputs[clone_at.slot].1[clone_at.row]
                    .iter()
                    .find(|cell| cell.get("name").and_then(Json::as_str) == Some(step.target_column.as_str()))
                    .and_then(|cell| cell.get("resolvedKeyValue"))
                    .map(Json::to_js_string)
                    .unwrap_or_default();
                let parent_schema = schema_fields_of(table_of(path_chain[step_index].table));
                match parent {
                    None => set_cell_value(&mut root_output.get_mut(&root_ref.table).unwrap()[root_ref.row], &parent_schema, &step.column, &key_value)?,
                    Some(parent) => set_cell_value(&mut linked_outputs[parent.slot].1[parent.row], &parent_schema, &step.column, &key_value)?,
                }
                parent = Some(clone_at);
            }
            let last = parent.unwrap();
            set_cell_value(&mut linked_outputs[last.slot].1[last.row], &schema_fields_of(target_table), &binding.column, &formatted)?;
        }
    }

    let with_rows = |entry: &Arc<TableEntry>, rows: Vec<Vec<Json>>| -> Arc<TableEntry> {
        let cells: Vec<Vec<RowCell>> = rows.into_iter().map(|row| row.into_iter().map(|cell| RowCell::Synth(SynthCell(cell))).collect()).collect();
        Arc::new(TableEntry {
            name: entry.name.clone(),
            file_name: entry.file_name.clone(),
            source_name: entry.source_name.clone(),
            source_path: entry.source_path.clone(),
            table: Arc::new(entry.table.with_rows(Some(cells))),
            adjusted: entry.adjusted.clone(),
            output: entry.output.clone(),
        })
    };

    let mut output: Vec<Arc<TableEntry>> = Vec::new();
    for (table_index, entry) in request.input.iter().enumerate() {
        if let Some(rows) = root_output.remove(&table_index) {
            output.push(with_rows(entry, rows));
            continue;
        }
        let reused = reused_keys.iter().find(|(name, _)| *name == normalize_table_name(&entry.name));
        let Some((_, reused)) = reused else {
            output.push(Arc::clone(entry));
            continue;
        };
        let remaining: Vec<Vec<RowCell>> = chunk_rows(entry).iter().filter(|row| !reused.contains(&row_key(&entry.table, row).unwrap_or_default())).cloned().collect();
        if !remaining.is_empty() {
            output.push(Arc::new(TableEntry {
                name: entry.name.clone(),
                file_name: entry.file_name.clone(),
                source_name: entry.source_name.clone(),
                source_path: entry.source_path.clone(),
                table: Arc::new(entry.table.with_rows(Some(remaining))),
                adjusted: entry.adjusted.clone(),
                output: entry.output.clone(),
            }));
        }
    }
    for (table_index, rows) in linked_outputs {
        output.push(with_rows(&tables[table_index], rows));
    }
    let _ = root_tables;
    Ok(output)
}

fn path_json(path: &[JoinStep]) -> String {
    Json::Arr(
        path.iter()
            .map(|step| {
                obj([
                    ("tableName", Json::Str(step.table_name.clone())),
                    ("column", Json::Str(step.column.clone())),
                    ("targetTable", Json::Str(step.target_table.clone())),
                    ("targetColumn", Json::Str(step.target_column.clone())),
                ])
            })
            .collect(),
    )
    .to_json_string()
}

/// `resolvePathChain`: the rows along the path, the root first.
fn resolve_chain(tables: &[Arc<TableEntry>], index: &RowIndex, path: &[JoinStep], root: RowRef) -> Option<Vec<RowRef>> {
    let mut chain = vec![root];
    let mut current = root;
    let mut current_name = tables[root.table].name.clone();
    for step in path {
        if normalize_table_name(&current_name) != normalize_table_name(&step.table_name) {
            return None;
        }
        let table = &tables[current.table].table;
        let row = &chunk_rows(&tables[current.table])[current.row];
        let reference = cell_text(table, row, &step.column).filter(|text| !text.is_empty())?;
        let next = index.get(&step.target_table, &step.target_column, &reference)?;
        chain.push(next);
        current = next;
        current_name = tables[next.table].name.clone();
    }
    Some(chain)
}

#[cfg(test)]
#[path = "onnx_rows_tests.rs"]
mod ported_tests;
