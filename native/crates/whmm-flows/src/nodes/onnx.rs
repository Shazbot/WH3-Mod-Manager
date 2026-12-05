//! `onnx` (ONNX Prediction): `executeOnnxNode`, `executeStandaloneOnnxNode` and `loadOnnxLinkedTableData`
//! (`src/nodeExecutor.ts`), and the inference of `src/nodeGraph/onnxInference.ts`.
//!
//! The node reads a model (or a bundle: a preprocessor plus one model per output column) from a source pack, builds input
//! tensors from the root table's rows through schema reference paths, runs it on ONNX Runtime (the CPU provider, the
//! library `onnxruntime-node` ships: see `onnx_runtime.rs`) and writes the predictions into copies of the rows. Models
//! are loaded per call, batches are 512 rows (or the model's fixed batch dimension), outputs are float32 or an error.
//!
//! Hazards replicated on purpose: every error text of the TypeScript, the order in which inputs and rows are evaluated,
//! `_whmm_<sha256[0..10]>` linked keys, JavaScript rounding and `String(number)` of the written values.
use std::collections::HashMap;
use std::sync::Arc;

use whmm_core::js::lower;

use crate::context::FlowContext;
use crate::data::{FlowData, TableSelectionData};
use crate::executor::NodeCall;
use crate::js_coerce::{js_trim, to_number};
use crate::json::Json;
use crate::model::NodeResult;
use crate::nodes::get_node_config;
use crate::nodes::onnx_flow::{
    is_safe_pack_path, join_pack_path, parse_bundle_metadata, parse_model_target, resolve_binding_value, unresolved_issues, validate_bundle_paths, Binding,
    BundlePaths, JoinStep, ModelDefinition, OutputBinding, OutputMode, PreprocessorInput, Schema, Value,
};
use crate::nodes::onnx_rows::{apply_predictions, chunk_rows, cell_text, normalize_table_name, ApplyRequest, PathResolver, RowRef};
use crate::nodes::tables::{db_name, rows_of, select_tables};
use crate::onnx_runtime::{intra_op_threads, Dim, Feed, OnnxModel, ValueMeta};
use crate::paths::join;
use crate::tables::{
    get_table_files_for_pack_and_tables, narrow_files_to_packs_with_tables, pack_index, resolve_effective_table_rows, EffectiveRowProvenance, TableEntry,
};

type Res<T> = Result<T, String>;

const BATCH_SIZE: usize = 512;

fn failure(message: impl Into<String>) -> Res<NodeResult<FlowData>> {
    Ok(NodeResult::failure(message))
}

fn text_field(config: &Json, key: &str) -> Option<String> {
    config.get(key).filter(|value| !matches!(value, Json::Null)).map(Json::to_js_string)
}

/// `config.key || fallback`.
fn text_or(config: &Json, key: &str, fallback: &str) -> String {
    match config.get(key) {
        Some(value) if value.is_truthy() => value.to_js_string(),
        _ => fallback.to_string(),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Inference (onnxInference.ts)

/// `assertTensorMetadata`: the feature width (`None` when it is dynamic and none was expected).
fn assert_tensor_metadata(metadata: Option<&ValueMeta>, label: &str, type_name: &str, expected_width: Option<i64>) -> Res<Option<i64>> {
    let Some(metadata) = metadata.filter(|metadata| metadata.is_tensor && metadata.type_name == type_name) else {
        return Err(format!("{label}: expected a {type_name} tensor"));
    };
    if metadata.shape.len() != 2 {
        return Err(format!("{label}: expected a rank-2 [batch, feature] tensor"));
    }
    let width = match &metadata.shape[1] {
        Dim::Fixed(width) => Some(*width),
        Dim::Symbolic(_) => None,
    };
    if let (Some(width), Some(expected)) = (width, expected_width) {
        if width != expected {
            return Err(format!("{label}: expected feature width {expected}, received {width}"));
        }
    }
    if let Some(width) = width {
        if width < 1 {
            return Err(format!("{label}: invalid feature width {width}"));
        }
    }
    Ok(width.or(expected_width))
}

/// `getBatchSize`.
fn batch_size_of(metadata: &[&ValueMeta], row_count: usize, requested: usize, label: &str) -> Res<usize> {
    let mut fixed: Vec<i64> = Vec::new();
    for value in metadata {
        if !value.is_tensor {
            return Err(format!("{label}: expected tensor metadata"));
        }
        let Some(Dim::Fixed(dimension)) = value.shape.first() else { continue };
        if *dimension < 1 {
            return Err(format!("{label}: invalid batch dimension {dimension}"));
        }
        if !fixed.contains(dimension) {
            fixed.push(*dimension);
        }
    }
    if fixed.len() > 1 {
        return Err(format!("{label}: tensor values use different fixed batch dimensions"));
    }
    let Some(fixed) = fixed.first().copied() else { return Ok(requested) };
    if !row_count.is_multiple_of(fixed as usize) {
        return Err(format!("{label}: requires fixed batches of {fixed}, but {row_count} rows cannot be divided evenly"));
    }
    Ok(fixed as usize)
}

/// `asFloatData`.
fn float_data(output: Option<&Vec<f32>>, label: &str) -> Res<Vec<f32>> {
    let Some(data) = output else { return Err(format!("{label}: expected float32 tensor output")) };
    if data.iter().any(|number| !number.is_finite()) {
        return Err(format!("{label}: produced a non-finite value"));
    }
    Ok(data.clone())
}

fn output_of<'a>(outputs: &'a [(String, Option<Vec<f32>>)], name: &str) -> Option<&'a Vec<f32>> {
    outputs.iter().find(|(candidate, _)| candidate == name).and_then(|(_, data)| data.as_ref())
}

fn meta_named<'a>(metadata: &'a [ValueMeta], name: &str) -> Option<&'a ValueMeta> {
    metadata.iter().find(|candidate| candidate.name == name)
}

/// One resolved input value per row, per descriptor (`buildOnnxInputTensors`): descriptor-major, rows in order, so the
/// first failing value is the one TypeScript meets first.
fn build_input_values(
    descriptors: &[(bool, Option<&Binding>)],
    rows: &[RowRef],
    categorical_missing: &str,
    resolver: &PathResolver,
) -> Res<Vec<Vec<Value>>> {
    let mut all = Vec::with_capacity(descriptors.len());
    for (is_string, binding) in descriptors {
        let mut values = Vec::with_capacity(rows.len());
        for root in rows {
            let mut lookup = |path: &[JoinStep], column: &str| -> Option<Option<String>> {
                let reached = resolver.resolve(path, *root)?;
                let (table, row) = resolver.row(reached);
                Some(cell_text(table, row, column))
            };
            values.push(resolve_binding_value(*binding, *is_string, categorical_missing, &mut lookup)?);
        }
        all.push(values);
    }
    Ok(all)
}

fn float_feed(values: &[Value]) -> Vec<f32> {
    values.iter().map(|value| value.to_number() as f32).collect()
}

fn text_feed(values: &[Value]) -> Vec<String> {
    values.iter().map(Value::to_text).collect()
}

fn runtime_path(ctx: &FlowContext) -> Res<String> {
    ctx.env.onnx_runtime_path.clone().ok_or_else(|| "ONNX Runtime is not available: onnxruntime-node ships no library for this platform".to_string())
}

pub struct StandaloneInput {
    pub name: String,
    pub is_string: bool,
    pub width: usize,
}

/// `inspectStandaloneOnnxBytes`.
pub struct StandaloneMetadata {
    pub inputs: Vec<StandaloneInput>,
    pub outputs: Vec<ValueMeta>,
    pub errors: Vec<String>,
}

pub fn inspect_standalone_bytes(dll_path: &str, bytes: &[u8]) -> Res<StandaloneMetadata> {
    let model = OnnxModel::create(dll_path, bytes, 1)?;
    let mut errors: Vec<String> = Vec::new();
    let mut inputs = Vec::new();
    for metadata in model.input_metadata() {
        let valid = metadata.is_tensor && metadata.shape.len() == 2 && (metadata.type_name == "float32" || metadata.type_name == "string");
        if !valid {
            errors.push(format!("Input '{}' must be a rank-2 float32 or string tensor", metadata.name));
            inputs.push(StandaloneInput { name: metadata.name, is_string: false, width: 1 });
            continue;
        }
        let width = match &metadata.shape[1] {
            Dim::Fixed(width) => *width,
            Dim::Symbolic(_) => 1,
        };
        if width < 1 {
            errors.push(format!("Input '{}' has invalid width {width}", metadata.name));
        }
        inputs.push(StandaloneInput { is_string: metadata.type_name == "string", name: metadata.name, width: width.max(1) as usize });
    }
    let outputs = model.output_metadata();
    if inputs.is_empty() {
        errors.push("Model has no inputs".to_string());
    }
    if outputs.is_empty() {
        errors.push("Model has no outputs".to_string());
    }
    Ok(StandaloneMetadata { inputs, outputs, errors })
}

/// `runOnnxStandaloneInference`.
fn run_standalone(
    dll_path: &str,
    model_bytes: &[u8],
    inputs: &[StandaloneInput],
    bindings: &HashMap<String, Vec<Binding>>,
    output_name: &str,
    rows: &[RowRef],
    resolver: &PathResolver,
) -> Res<HashMap<String, Vec<f32>>> {
    let row_count = rows.len();
    let mut result = HashMap::new();
    if row_count == 0 {
        result.insert("standalone".to_string(), Vec::new());
        return Ok(result);
    }
    let mut session = OnnxModel::create(dll_path, model_bytes, intra_op_threads(None))?;
    let input_names = session.input_names();
    if input_names.len() != inputs.len() || inputs.iter().any(|input| !input_names.contains(&input.name)) {
        return Err("Standalone model input metadata changed; inspect the packed model again".to_string());
    }
    if !session.output_names().contains(&output_name.to_string()) {
        return Err(format!("Standalone model output '{output_name}' does not exist"));
    }
    let input_metadata = session.input_metadata();
    for input in inputs {
        let metadata = meta_named(&input_metadata, &input.name);
        assert_tensor_metadata(metadata, &format!("standalone input '{}'", input.name), if input.is_string { "string" } else { "float32" }, Some(input.width as i64))?;
        let found = bindings.get(&input.name).map_or(0, Vec::len);
        if found != input.width {
            return Err(format!("Standalone input '{}' needs {} feature bindings; found {found}", input.name, input.width));
        }
    }
    let output_metadata = session.output_metadata();
    let output_meta = meta_named(&output_metadata, output_name);
    assert_tensor_metadata(output_meta, &format!("standalone output '{output_name}'"), "float32", Some(1))?;
    let Some(output_meta) = output_meta.filter(|meta| meta.is_tensor) else { return Err(format!("Standalone output '{output_name}' must be a tensor")) };
    let mut all_metadata: Vec<&ValueMeta> = input_metadata.iter().collect();
    all_metadata.push(output_meta);
    let batch = batch_size_of(&all_metadata, row_count, BATCH_SIZE, "standalone model")?;
    let mut predictions: Vec<f32> = vec![0.0; row_count];
    let mut offset = 0;
    while offset < row_count {
        let batch_rows = &rows[offset..(offset + batch).min(row_count)];
        // Descriptors of every input, flattened in input order.
        let mut descriptors: Vec<(bool, Option<&Binding>)> = Vec::new();
        for input in inputs {
            for binding in &bindings[&input.name] {
                descriptors.push((input.is_string, Some(binding)));
            }
        }
        let values = build_input_values(&descriptors, batch_rows, "__MISSING__", resolver)?;
        let mut feeds: Vec<(String, Feed)> = Vec::new();
        let mut descriptor = 0;
        for input in inputs {
            let columns = &values[descriptor..descriptor + input.width];
            descriptor += input.width;
            let shape = vec![batch_rows.len() as i64, input.width as i64];
            if !input.is_string {
                let mut data = vec![0f32; batch_rows.len() * input.width];
                for row in 0..batch_rows.len() {
                    for (column, column_values) in columns.iter().enumerate() {
                        let value = column_values[row].to_number() as f32;
                        if !value.is_finite() {
                            return Err(format!("Standalone input '{}' contains a non-finite value", input.name));
                        }
                        data[row * input.width + column] = value;
                    }
                }
                feeds.push((input.name.clone(), Feed::Float(shape, data)));
            } else {
                let mut data = vec![String::new(); batch_rows.len() * input.width];
                for row in 0..batch_rows.len() {
                    for (column, column_values) in columns.iter().enumerate() {
                        data[row * input.width + column] = column_values[row].to_text();
                    }
                }
                feeds.push((input.name.clone(), Feed::Text(shape, data)));
            }
        }
        let outputs = session.run(feeds)?;
        let label = format!("standalone output '{output_name}'");
        let output = float_data(output_of(&outputs, output_name), &label)?;
        if output.len() != batch_rows.len() {
            return Err(format!("Standalone output returned {} predictions for {} rows", output.len(), batch_rows.len()));
        }
        predictions[offset..offset + output.len()].copy_from_slice(&output);
        offset += batch;
    }
    result.insert("standalone".to_string(), predictions);
    Ok(result)
}

pub struct ModelPayload {
    pub definition: ModelDefinition,
    pub bytes: Option<Vec<u8>>,
}

/// `runOnnxInference`.
#[allow(clippy::too_many_arguments)]
fn run_bundle(
    dll_path: &str,
    preprocessor_bytes: &[u8],
    preprocessor_output: &str,
    inputs: &[PreprocessorInput],
    bindings: &HashMap<String, Binding>,
    categorical_missing: &str,
    rows: &[RowRef],
    models: &[ModelPayload],
    resolver: &PathResolver,
) -> Res<HashMap<String, Vec<f32>>> {
    let row_count = rows.len();
    let mut result: HashMap<String, Vec<f32>> = HashMap::new();
    if row_count == 0 {
        for model in models {
            result.insert(model.definition.key.clone(), Vec::new());
        }
        return Ok(result);
    }
    let threads = intra_op_threads(None);
    let mut preprocessor = OnnxModel::create(dll_path, preprocessor_bytes, threads)?;
    let expected_names: Vec<&str> = inputs.iter().map(|input| input.name.as_str()).collect();
    let actual_names = preprocessor.input_names();
    if actual_names.len() != expected_names.len() || expected_names.iter().any(|name| !actual_names.iter().any(|actual| actual == name)) {
        return Err("preprocessor ONNX inputs do not match preprocessor.json".to_string());
    }
    let input_metadata = preprocessor.input_metadata();
    let mut preprocessor_input_metadata: Vec<&ValueMeta> = Vec::new();
    for input in inputs {
        let metadata = meta_named(&input_metadata, &input.name);
        assert_tensor_metadata(metadata, &format!("preprocessor input '{}'", input.name), if input.is_string { "string" } else { "float32" }, None)?;
        if let Some(metadata) = metadata {
            if metadata.is_tensor {
                if let Some(Dim::Fixed(width)) = metadata.shape.get(1) {
                    if *width != 1 {
                        return Err(format!("preprocessor input '{}': expected shape [batch, 1]", input.name));
                    }
                }
            }
            preprocessor_input_metadata.push(metadata);
        }
    }
    let output_names = preprocessor.output_names();
    if output_names.len() != 1 || output_names[0] != preprocessor_output {
        return Err(format!("preprocessor ONNX must produce '{preprocessor_output}' as its only output"));
    }
    let output_metadata = preprocessor.output_metadata();
    let Some(transformed_width) = assert_tensor_metadata(meta_named(&output_metadata, preprocessor_output), "preprocessor output", "float32", None)? else {
        return Err("preprocessor output feature width is dynamic and cannot be inferred".to_string());
    };
    let output_meta = meta_named(&output_metadata, preprocessor_output).unwrap();
    let mut all_metadata = preprocessor_input_metadata.clone();
    all_metadata.push(output_meta);
    let preprocessor_batch = batch_size_of(&all_metadata, row_count, BATCH_SIZE, "preprocessor")?;
    let width = transformed_width as usize;
    let value_count = row_count * width;
    let bytes = value_count * 4;
    if bytes > 256 * 1024 * 1024 {
        return Err(format!("ONNX preprocessing output would use {} MiB; limit is 256 MiB. Reduce the input row count.", (bytes as f64 / 1024.0 / 1024.0).ceil()));
    }
    let mut transformed = vec![0f32; value_count];
    let mut offset = 0;
    while offset < row_count {
        let batch_rows = &rows[offset..(offset + preprocessor_batch).min(row_count)];
        let descriptors: Vec<(bool, Option<&Binding>)> = inputs.iter().map(|input| (input.is_string, bindings.get(&input.name))).collect();
        let values = build_input_values(&descriptors, batch_rows, categorical_missing, resolver)?;
        let mut feeds: Vec<(String, Feed)> = Vec::new();
        for (input, column) in inputs.iter().zip(&values) {
            let shape = vec![batch_rows.len() as i64, 1];
            feeds.push((input.name.clone(), if input.is_string { Feed::Text(shape, text_feed(column)) } else { Feed::Float(shape, float_feed(column)) }));
        }
        let outputs = preprocessor.run(feeds)?;
        let features = float_data(output_of(&outputs, preprocessor_output), "preprocessor output")?;
        let expected = batch_rows.len() * width;
        if features.len() != expected {
            return Err(format!("preprocessor output has {} values; expected {expected}", features.len()));
        }
        transformed[offset * width..offset * width + expected].copy_from_slice(&features);
        offset += preprocessor_batch;
    }

    for model in models {
        let key = &model.definition.key;
        if let Some(constant) = model.definition.constant {
            if !constant.is_finite() {
                return Err(format!("Model '{key}' has a non-finite constant"));
            }
            result.insert(key.clone(), vec![constant as f32; row_count]);
            continue;
        }
        let Some(bytes) = &model.bytes else { return Err(format!("Missing ONNX model bytes for '{key}'")) };
        let mut session = OnnxModel::create(dll_path, bytes, threads)?;
        if session.input_names().len() != 1 || session.output_names().len() != 1 {
            return Err(format!("Model '{key}' must have one tensor input and one tensor output"));
        }
        let model_inputs = session.input_metadata();
        let input_width = assert_tensor_metadata(model_inputs.first(), &format!("model '{key}' input"), "float32", Some(transformed_width))?;
        if input_width != Some(transformed_width) {
            return Err(format!("Model '{key}' expects {} features; preprocessor emits {transformed_width}", input_width.map_or("undefined".to_string(), |width| width.to_string())));
        }
        let model_outputs = session.output_metadata();
        assert_tensor_metadata(model_outputs.first(), &format!("model '{key}' output"), "float32", Some(1))?;
        let all: Vec<&ValueMeta> = model_inputs.iter().chain(model_outputs.iter()).collect();
        let model_batch = batch_size_of(&all, row_count, BATCH_SIZE, &format!("model '{key}'"))?;
        let input_name = session.input_names().remove(0);
        let output_name = session.output_names().remove(0);
        let mut predictions: Vec<f32> = vec![0.0; row_count];
        let mut offset = 0;
        while offset < row_count {
            let batch_count = model_batch.min(row_count - offset);
            let start = offset * width;
            let data = transformed[start..start + batch_count * width].to_vec();
            let outputs = session.run(vec![(input_name.clone(), Feed::Float(vec![batch_count as i64, width as i64], data))])?;
            let values = float_data(output_of(&outputs, &output_name), &format!("model '{key}' output"))?;
            if values.len() != batch_count {
                return Err(format!("Model '{key}' returned {} predictions for {batch_count} rows", values.len()));
            }
            predictions[offset..offset + batch_count].copy_from_slice(&values);
            offset += model_batch;
        }
        result.insert(key.clone(), predictions);
    }
    Ok(result)
}

// ---------------------------------------------------------------------------------------------------------------
// The node

fn normalized_pack_name(value: &str) -> String {
    lower(value.replace('\\', "/").rsplit('/').next().unwrap_or(""))
}

pub(super) fn pack_file_key(value: &str) -> String {
    let mut text = value.replace('/', "\\");
    while text.contains("\\\\") {
        text = text.replace("\\\\", "\\");
    }
    lower(text.trim_start_matches('\\').trim())
}

/// `resolveOnnxSourcePackPath`.
fn resolve_source_pack_path(ctx: &FlowContext, selected: Option<&str>) -> Res<String> {
    let selected_name = selected.map(|name| js_trim(name).to_string()).filter(|name| !name.is_empty());
    let owning = ctx.flow_source_pack_path.clone().filter(|path| !path.is_empty());
    let Some(selected_name) = selected_name else {
        return owning.ok_or_else(|| "ONNX needs a flow-owning pack or an explicitly selected source pack".to_string());
    };
    if let (Some(path), Some(name)) = (&owning, ctx.flow_source_pack_name.as_ref()) {
        if lower(name) == lower(&selected_name) {
            return Ok(path.clone());
        }
    }
    let name_key = lower(&selected_name);
    let file_key = normalized_pack_name(&selected_name);
    let mut matches: Vec<(String, String)> = Vec::new();
    for pack in &ctx.env.native_patch_packs {
        if lower(&pack.name) != name_key && normalized_pack_name(&pack.path) != file_key {
            continue;
        }
        let resolved = if cfg!(windows) { crate::paths::resolve(&pack.path).replace('\\', "/").to_lowercase() } else { crate::paths::resolve(&pack.path) };
        match matches.iter_mut().find(|(key, _)| *key == resolved) {
            Some(slot) => slot.1 = pack.path.clone(),
            None => matches.push((resolved, pack.path.clone())),
        }
    }
    match matches.len() {
        1 => Ok(matches.remove(0).1),
        0 => Err(format!("Selected ONNX source pack '{selected_name}' is not available")),
        _ => Err(format!("Selected ONNX source pack name '{selected_name}' is ambiguous")),
    }
}

/// `loadOnnxLinkedTableData`: `(linkedTableData, collisionTableData)`.
/// `(linkedTableData, collisionTableData)`.
type LinkedTables = (Vec<Arc<TableEntry>>, Vec<Arc<TableEntry>>);

fn load_linked_table_data(
    ctx: &mut FlowContext,
    call: &mut NodeCall<'_, FlowData>,
    input: &TableSelectionData,
    linked_table_names: &[String],
) -> Res<LinkedTables> {
    let schema_table_names: Vec<String> = linked_table_names.iter().map(|name| format!("db\\{}", normalize_table_name(name))).collect();
    let mut source_files: Vec<(String, Json)> = Vec::new();
    let set = |key: String, file: Json, files: &mut Vec<(String, Json)>| match files.iter_mut().find(|(existing, _)| *existing == key) {
        Some(slot) => slot.1 = file,
        None => files.push((key, file)),
    };
    for file in &input.source_files {
        if let Some(path) = file.get("path").filter(|path| path.is_truthy()).map(Json::to_js_string) {
            set(lower(&path), file.clone(), &mut source_files);
        }
    }
    for entry in &input.tables {
        if !entry.source_path.is_empty() {
            let file = crate::json::obj([("name", Json::Str(entry.source_name.clone())), ("path", Json::Str(entry.source_path.clone())), ("loaded", Json::Bool(true))]);
            set(lower(&entry.source_path), file, &mut source_files);
        }
    }
    let folder = ctx.env.data_folder.clone();
    if !folder.is_empty() {
        for name in ctx.env.app_data.all_vanilla_pack_names.clone() {
            let path = join(&folder, &name);
            if std::path::Path::new(&path).exists() {
                let file = crate::json::obj([("name", Json::Str(name.clone())), ("path", Json::Str(path.clone())), ("loaded", Json::Bool(true))]);
                set(lower(&path), file, &mut source_files);
            }
        }
    }
    let files: Vec<Json> = source_files.into_iter().map(|(_, file)| file).filter(|file| !matches!(file.get("loaded"), Some(Json::Bool(false)))).collect();
    let matching = if schema_table_names.is_empty() { Vec::new() } else { narrow_files_to_packs_with_tables(ctx, &files, &schema_table_names) };
    let mut collision: Vec<Arc<TableEntry>> = Vec::new();
    for file in &matching {
        if !file.get("loaded").is_some_and(Json::is_truthy) {
            continue;
        }
        let Some(path) = file.get("path").and_then(Json::as_str) else { continue };
        let (source_name, source_path, tables) = get_table_files_for_pack_and_tables(ctx, call.scope, path, &schema_table_names)?;
        for (table_name, found) in schema_table_names.iter().zip(&tables) {
            for table in found {
                collision.push(Arc::new(TableEntry {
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
    let linked = resolve_effective_table_rows(&collision, &mut EffectiveRowProvenance::default());
    Ok((linked, collision))
}

fn field_type_of(schema: &Schema, table: &str, column: &str) -> Option<(String, bool)> {
    schema.fields_of(table).iter().find(|field| field.get("name").and_then(Json::as_str) == Some(column)).map(|field| {
        (field.get("field_type").map(Json::to_js_string).unwrap_or_default(), field.get("is_key").is_some_and(Json::is_truthy))
    })
}

const NUMERIC_TYPES: [&str; 7] = ["Boolean", "I16", "I32", "I64", "F32", "F64", "ColourRGB"];

/// The packed file a lower-cased path key names.
fn packed_name(index: &crate::tables::PackIndexEntry, key: &str) -> Option<String> {
    let mut found = None;
    for file in &index.files {
        if pack_file_key(&file.name) == key {
            found = Some(file.name.clone());
        }
    }
    found
}

fn packed_bytes(index: &crate::tables::PackIndexEntry, name: &str, label: &str) -> Res<Vec<u8>> {
    if !index.files.iter().any(|file| file.name == name) {
        return Err(format!("ONNX packed file '{label}' has no readable payload"));
    }
    index.payload_of(name)
}

/// `{...inferred, ...(config.outputBindings?.[key] || {})}`.
fn overlay_output_binding(base: OutputBinding, overlay: Option<&Json>) -> Res<OutputBinding> {
    let mut binding = base;
    let Some(overlay) = overlay.filter(|overlay| overlay.is_truthy()) else { return Ok(binding) };
    if let Some(value) = overlay.get("enabled") {
        binding.enabled = value.is_truthy();
    }
    if let Some(value) = overlay.get("tableName") {
        binding.table_name = value.to_js_string();
    }
    if let Some(value) = overlay.get("column") {
        binding.column = if value.is_truthy() { value.to_js_string() } else { String::new() };
    }
    if let Some(value) = overlay.get("path") {
        match value {
            Json::Arr(steps) => binding.path = steps.iter().map(JoinStep::from_json).collect(),
            _ => return Err("Cannot read properties of undefined (reading 'length')".to_string()),
        }
    }
    if let Some(value) = overlay.get("mode") {
        binding.mode = match value.as_str() {
            Some("replace") => OutputMode::Replace,
            Some("delta") => OutputMode::Delta,
            _ => OutputMode::Add,
        };
    }
    if let Some(value) = overlay.get("strength") {
        binding.strength = Some(value.clone());
    }
    if let Some(value) = overlay.get("roundPrediction") {
        binding.round_prediction = value.is_truthy();
    }
    Ok(binding)
}

fn push_unique(names: &mut Vec<String>, name: &str) {
    if !names.iter().any(|existing| existing == name) {
        names.push(name.to_string());
    }
}

/// Which tables a binding's path walks into (`linkedTableNames`).
fn binding_path_tables(binding: &Binding, names: &mut Vec<String>) {
    if let Binding::Column { path, .. } | Binding::ColumnPresent { path, .. } | Binding::ReferencePresent { path, .. } = binding {
        for step in path {
            push_unique(names, &step.target_table);
        }
    }
}

fn clone_identity(ctx: &FlowContext, node_id: &str) -> String {
    [ctx.flow_source_pack_name.clone().filter(|name| !name.is_empty()).unwrap_or_else(|| "manual".to_string()), ctx.flow_file_name.clone().unwrap_or_default(), node_id.to_string()].join("|")
}

fn strength_of(config: &Json, message: &str) -> Res<f64> {
    let strength = match config.get("strength") {
        None => 1.0,
        Some(value) => to_number(Some(value)),
    };
    if !strength.is_finite() {
        return Err(message.to_string());
    }
    Ok(strength)
}

fn tables_result(tables: Vec<Arc<TableEntry>>, source_files: Vec<Json>) -> NodeResult<FlowData> {
    NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData { tables, source_files }))))
}

fn root_rows_of(call: &mut NodeCall<'_, FlowData>, input: &TableSelectionData, root_key: &str) -> Vec<RowRef> {
    let mut rows = Vec::new();
    for (table_index, entry) in input.tables.iter().enumerate() {
        if normalize_table_name(&entry.name) != root_key {
            continue;
        }
        let count = rows_of(call.scope, &entry.table).len();
        for row in 0..count {
            rows.push(RowRef { table: table_index, row });
        }
    }
    rows
}

/// `executeStandaloneOnnxNode`.
fn standalone(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>, input: &Arc<TableSelectionData>, config: &Json) -> Res<NodeResult<FlowData>> {
    let root_table_name = text_or(config, "rootTableName", "main_units_tables");
    let root_key = normalize_table_name(&root_table_name);
    if !input.tables.iter().any(|table| normalize_table_name(&table.name) == root_key) {
        return Err(format!("Input has no rows for root table '{root_table_name}'"));
    }
    let model_path = text_field(config, "standaloneModelPath").map(|text| js_trim(&text).to_string()).unwrap_or_default();
    if model_path.is_empty() {
        return Err("Choose a relative packed-file path for the standalone ONNX model".to_string());
    }
    let mut chars = model_path.chars();
    let drive = matches!((chars.next(), chars.next()), (Some(letter), Some(':')) if letter.is_ascii_alphabetic());
    if drive || model_path.replace('\\', "/").starts_with('/') {
        return Err("Standalone model path must be relative to the source pack".to_string());
    }
    let packed_model_path = model_path.replace('\\', "/");
    if !is_safe_pack_path(&packed_model_path) {
        return Err("Standalone model path must be a safe relative packed-file path".to_string());
    }
    let source_pack_path = resolve_source_pack_path(ctx, config.get("selectedPackName").and_then(Json::as_str))?;
    let index = pack_index(ctx, &source_pack_path)?;
    let Some(indexed_model_path) = packed_name(&index, &pack_file_key(&packed_model_path.replace('/', "\\"))) else {
        return Err(format!("Source pack is missing standalone model '{packed_model_path}'"));
    };
    let model_bytes = packed_bytes(&index, &indexed_model_path, &packed_model_path)?;
    let dll = runtime_path(ctx)?;
    let metadata = inspect_standalone_bytes(&dll, &model_bytes)?;
    if !metadata.errors.is_empty() {
        return Err(metadata.errors.join("\n"));
    }
    let output_name = config.get("standaloneOutputName").filter(|value| value.is_truthy()).map(Json::to_js_string).or_else(|| metadata.outputs.first().map(|output| output.name.clone()));
    let Some(output_name) = output_name.filter(|name| metadata.outputs.iter().any(|output| output.name == *name)) else {
        return Err("Choose an output tensor from the standalone ONNX model".to_string());
    };
    let schema = Schema::build(&ctx.env.schemas, &ctx.env.default_table_versions);
    let mut input_bindings: HashMap<String, Vec<Binding>> = HashMap::new();
    let mut input_order: Vec<String> = Vec::new();
    let stored_bindings = config.get("standaloneInputBindings");
    for item in &metadata.inputs {
        let stored: Vec<&Json> = stored_bindings.and_then(|all| all.get(&item.name)).and_then(Json::as_arr).map(|list| list.iter().collect()).unwrap_or_default();
        let inferred = (item.width == 1).then(|| schema.infer_input_binding(&item.name, &root_table_name));
        let mut bindings: Vec<Binding> = Vec::new();
        for index in 0..item.width {
            let binding = match stored.get(index).filter(|value| value.is_truthy()) {
                Some(stored) => Binding::from_json(stored)?,
                None => match (index == 0).then(|| inferred.clone()).flatten() {
                    Some(inferred) => inferred,
                    None => Binding::Unresolved { reason: Some(format!("Assign feature {} of '{}'", index + 1, item.name)) },
                },
            };
            bindings.push(binding);
        }
        for binding in &bindings {
            if let Binding::Unresolved { reason } = binding {
                return Err(format!("Assign all standalone model inputs:\n{}: {}", item.name, reason.clone().unwrap_or_else(|| "unresolved".to_string())));
            }
            if let Some(path) = binding.path() {
                let table_name = match binding {
                    Binding::Column { table_name, .. } | Binding::ColumnPresent { table_name, .. } | Binding::ReferencePresent { table_name, .. } => table_name,
                    _ => unreachable!(),
                };
                if !schema.is_valid_forward_path(path, &root_table_name, table_name) {
                    return Err(format!("Standalone input '{}' has an invalid or stale schema reference path", item.name));
                }
                if let Binding::Column { column, .. } | Binding::ColumnPresent { column, .. } = binding {
                    let Some((field_type, _)) = field_type_of(&schema, table_name, column) else {
                        return Err(format!("Standalone input '{}' maps to missing column '{table_name}.{column}'", item.name));
                    };
                    if matches!(binding, Binding::Column { .. }) && (!item.is_string) != NUMERIC_TYPES.contains(&field_type.as_str()) {
                        return Err(format!("Standalone input '{}' type does not match '{table_name}.{column}'", item.name));
                    }
                }
            }
        }
        input_order.push(item.name.clone());
        input_bindings.insert(item.name.clone(), bindings);
    }
    let target_name = {
        let last = model_path.rsplit(['\\', '/']).next().unwrap_or("");
        let lowered = lower(last);
        if lowered.ends_with(".onnx") { last[..last.len() - 5].to_string() } else { last.to_string() }
    };
    let inferred_target = parse_model_target(&target_name).ok();
    let default_binding = OutputBinding {
        enabled: true,
        table_name: inferred_target.as_ref().map(|target| target.table_name.clone()).unwrap_or_else(|| root_table_name.clone()),
        column: inferred_target.as_ref().map(|target| target.column.clone()).unwrap_or_default(),
        path: Vec::new(),
        mode: OutputMode::Replace,
        strength: None,
        round_prediction: false,
    };
    let output_binding = overlay_output_binding(default_binding, config.get("outputBindings").and_then(|bindings| bindings.get("standalone")))?;
    if output_binding.column.is_empty() {
        return Err("Set a destination column for the standalone model output".to_string());
    }
    if !schema.is_valid_forward_path(&output_binding.path, &root_table_name, &output_binding.table_name) {
        return Err(format!("Standalone output needs a valid forward schema reference path to '{}'", output_binding.table_name));
    }
    let target_ok = field_type_of(&schema, &output_binding.table_name, &output_binding.column).is_some_and(|(field_type, _)| ["Boolean", "I16", "I32", "I64", "F32", "F64"].contains(&field_type.as_str()));
    if !target_ok {
        return Err(format!("Standalone output targets missing or non-numeric column '{}.{}'", output_binding.table_name, output_binding.column));
    }
    for step in &output_binding.path {
        let keys: Vec<String> = schema
            .fields_of(&step.target_table)
            .iter()
            .filter(|field| field.get("is_key").is_some_and(Json::is_truthy))
            .map(|field| field.get("name").map(Json::to_js_string).unwrap_or_default())
            .collect();
        if keys.len() != 1 || keys[0] != step.target_column {
            return Err(format!("Standalone output cannot safely clone linked rows at '{}.{}'", step.target_table, step.target_column));
        }
    }
    let mut linked_table_names: Vec<String> = Vec::new();
    for name in &input_order {
        for binding in &input_bindings[name] {
            binding_path_tables(binding, &mut linked_table_names);
        }
    }
    for step in &output_binding.path {
        push_unique(&mut linked_table_names, &step.target_table);
    }
    let (linked, collision) = load_linked_table_data(ctx, call, input, &linked_table_names)?;
    let root_rows = root_rows_of(call, input, &root_key);
    let resolver = PathResolver::new(&input.tables, &linked);
    let predictions = run_standalone(&dll, &model_bytes, &metadata.inputs, &input_bindings, &output_name, &root_rows, &resolver)?;
    let model = ModelDefinition { key: "standalone".to_string(), file: Some(model_path.clone()), constant: None, default_table_name: output_binding.table_name.clone(), default_column: output_binding.column.clone() };
    let strength = strength_of(config, "ONNX add strength must be a finite number")?;
    let mut bindings = HashMap::new();
    bindings.insert("standalone".to_string(), output_binding);
    let models = [model];
    let output = apply_predictions(&ApplyRequest {
        input: &input.tables,
        root_table_name: &root_table_name,
        models: &models,
        bindings: &bindings,
        predictions: &predictions,
        linked: &linked,
        collision: &collision,
        strength,
        clone_identity: &clone_identity(ctx, call.node_id),
        reuse_existing_keys: !matches!(config.get("reuseExistingKeys"), Some(Json::Bool(false))),
    })?;
    Ok(tables_result(output, input.source_files.clone()))
}

/// `executeOnnxNode`.
pub fn onnx(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>) -> Res<NodeResult<FlowData>> {
    let input_data = call.input.one().cloned();
    let (selection, pack_files) = match &input_data {
        Some(FlowData::Tables(selection)) => (Some(Arc::clone(selection)), None),
        Some(FlowData::Json(json)) if json.get("type").and_then(Json::as_str) == Some("PackFiles") => (None, Some(json.clone())),
        _ => return failure("Invalid input: ONNX expects PackFiles data"),
    };
    let Some(config) = get_node_config(call.config, call.text_value).filter(Json::is_truthy) else { return failure("Invalid ONNX node configuration") };
    let root_table_name = text_or(&config, "rootTableName", "main_units_tables");
    let input: Arc<TableSelectionData> = match (selection, pack_files) {
        (Some(selection), _) => selection,
        (None, Some(files)) => {
            if !matches!(files.get("files"), Some(Json::Arr(_))) {
                return failure("Invalid PackFiles input");
            }
            let selected = select_tables(ctx, call.scope, &files, &[db_name(&normalize_table_name(&root_table_name))]);
            if !selected.success {
                return Ok(selected);
            }
            match selected.data {
                Some(FlowData::Tables(selection)) => selection,
                _ => return failure("Invalid table input"),
            }
        }
        _ => return failure("Invalid input: ONNX expects PackFiles data"),
    };
    if input.tables.is_empty() {
        return Ok(NodeResult::ok(Some(FlowData::Tables(input))));
    }
    if config.get("mode").and_then(Json::as_str) == Some("standalone") {
        return standalone(ctx, call, &input, &config);
    }

    let paths = BundlePaths {
        models_directory: text_field(&config, "modelsDirectory").unwrap_or_else(|| "onnx_models".to_string()),
        models_manifest_path: text_field(&config, "modelsManifestPath").unwrap_or_else(|| "onnx_models/models.json".to_string()),
        preprocessor_manifest_path: text_field(&config, "preprocessorManifestPath").unwrap_or_else(|| "onnx_models/preprocessor.json".to_string()),
        preprocessor_model_path: text_field(&config, "preprocessorModelPath").unwrap_or_else(|| "onnx_models/preprocessor.onnx".to_string()),
    };
    validate_bundle_paths(&paths)?;
    let source_pack_path = resolve_source_pack_path(ctx, config.get("selectedPackName").and_then(Json::as_str))?;
    let index = pack_index(ctx, &source_pack_path)?;
    let manifest_packed = paths.models_manifest_path.replace('/', "\\");
    let preprocessor_manifest_packed = paths.preprocessor_manifest_path.replace('/', "\\");
    let preprocessor_model_packed = paths.preprocessor_model_path.replace('/', "\\");
    let manifest_index = packed_name(&index, &pack_file_key(&manifest_packed));
    let preprocessor_manifest_index = packed_name(&index, &pack_file_key(&preprocessor_manifest_packed));
    let (Some(manifest_name), Some(preprocessor_manifest_name)) = (manifest_index, preprocessor_manifest_index) else {
        return Err(format!("ONNX bundle is missing '{}' or '{}'", paths.models_manifest_path, paths.preprocessor_manifest_path));
    };
    let manifest_text = String::from_utf8_lossy(&packed_bytes(&index, &manifest_name, &paths.models_manifest_path)?).into_owned();
    let preprocessor_text = String::from_utf8_lossy(&packed_bytes(&index, &preprocessor_manifest_name, &paths.preprocessor_manifest_path)?).into_owned();
    let metadata = parse_bundle_metadata(&manifest_text, &preprocessor_text)?;

    let root_key = normalize_table_name(&root_table_name);
    if !input.tables.iter().any(|table| normalize_table_name(&table.name) == root_key) {
        return Err(format!("Input has no rows for root table '{root_table_name}'"));
    }
    let schema = Schema::build(&ctx.env.schemas, &ctx.env.default_table_versions);
    let mut input_bindings: HashMap<String, Binding> = HashMap::new();
    let mut binding_order: Vec<String> = Vec::new();
    for item in &metadata.inputs {
        let inferred = schema.infer_input_binding(&item.name, &root_table_name);
        let configured = config.get("inputBindings").and_then(|all| all.get(&item.name)).filter(|value| !matches!(value, Json::Null));
        let binding = match configured {
            Some(value) => Binding::from_json(value)?,
            None => inferred,
        };
        if let Some(path) = binding.path() {
            let table_name = match &binding {
                Binding::Column { table_name, .. } | Binding::ColumnPresent { table_name, .. } | Binding::ReferencePresent { table_name, .. } => table_name.clone(),
                _ => unreachable!(),
            };
            if !schema.is_valid_forward_path(path, &root_table_name, &table_name) {
                return Err(format!("Input '{}' has an invalid or stale schema reference path", item.name));
            }
            if let Binding::Column { column, .. } | Binding::ColumnPresent { column, .. } = &binding {
                let Some((field_type, _)) = field_type_of(&schema, &table_name, column) else {
                    return Err(format!("Input '{}' maps to missing column '{table_name}.{column}'", item.name));
                };
                let source_is_numeric = NUMERIC_TYPES.contains(&field_type.as_str());
                if matches!(binding, Binding::Column { .. }) && (!item.is_string) != source_is_numeric {
                    return Err(format!("Input '{}' expects {}, but '{table_name}.{column}' is {field_type}", item.name, if item.is_string { "string" } else { "float32" }));
                }
            }
        }
        binding_order.push(item.name.clone());
        input_bindings.insert(item.name.clone(), binding);
    }
    let unresolved = unresolved_issues(&metadata.inputs, &input_bindings);
    if !unresolved.is_empty() {
        return Err(format!("Assign all ONNX inputs before running:\n{}", unresolved.join("\n")));
    }

    let mut output_bindings: HashMap<String, OutputBinding> = HashMap::new();
    let mut active_models: Vec<ModelDefinition> = Vec::new();
    for model in &metadata.models {
        let inferred = schema.infer_output_binding(model, &root_table_name);
        let binding = overlay_output_binding(inferred, config.get("outputBindings").and_then(|all| all.get(&model.key)))?;
        if !binding.enabled {
            output_bindings.insert(model.key.clone(), binding);
            continue;
        }
        if !schema.is_valid_forward_path(&binding.path, &root_table_name, &binding.table_name) {
            return Err(format!("Output '{}' needs a valid forward schema reference path to '{}'", model.key, binding.table_name));
        }
        let Some((field_type, _)) = field_type_of(&schema, &binding.table_name, &binding.column) else {
            return Err(format!("Output '{}' targets missing column '{}.{}'", model.key, binding.table_name, binding.column));
        };
        if !["Boolean", "I16", "I32", "I64", "F32", "F64"].contains(&field_type.as_str()) {
            return Err(format!("Output '{}' targets non-numeric column '{}.{}'", model.key, binding.table_name, binding.column));
        }
        for step in &binding.path {
            let keys: Vec<String> = schema
                .fields_of(&step.target_table)
                .iter()
                .filter(|field| field.get("is_key").is_some_and(Json::is_truthy))
                .map(|field| field.get("name").map(Json::to_js_string).unwrap_or_default())
                .collect();
            if keys.len() != 1 || keys[0] != step.target_column {
                return Err(format!("Output '{}' cannot safely clone linked rows at '{}.{}'", model.key, step.target_table, step.target_column));
            }
        }
        output_bindings.insert(model.key.clone(), binding);
        active_models.push(model.clone());
    }
    if active_models.is_empty() {
        return Err("Enable at least one ONNX output".to_string());
    }

    let mut linked_table_names: Vec<String> = Vec::new();
    for name in &binding_order {
        binding_path_tables(&input_bindings[name], &mut linked_table_names);
    }
    for model in &active_models {
        for step in &output_bindings[&model.key].path {
            push_unique(&mut linked_table_names, &step.target_table);
        }
    }
    let (linked, collision) = load_linked_table_data(ctx, call, &input, &linked_table_names)?;

    let mut model_paths: Vec<String> = Vec::new();
    for model in active_models.iter().filter(|model| model.file.is_some()) {
        model_paths.push(join_pack_path(&paths.models_directory, model.file.as_ref().unwrap())?);
    }
    let mut required: Vec<String> = vec![preprocessor_model_packed.clone()];
    required.extend(model_paths.iter().map(|name| name.replace('/', "\\")));
    for name in &required {
        if packed_name(&index, &pack_file_key(name)).is_none() {
            return Err(format!("ONNX bundle is missing model payload '{name}'"));
        }
    }
    let preprocessor_name = packed_name(&index, &pack_file_key(&preprocessor_model_packed)).unwrap();
    let preprocessor_bytes = packed_bytes(&index, &preprocessor_name, &paths.preprocessor_model_path)?;
    let mut payloads: Vec<ModelPayload> = Vec::new();
    for definition in &active_models {
        let bytes = match &definition.file {
            Some(file) => {
                let packed = join_pack_path(&paths.models_directory, file)?;
                let name = packed_name(&index, &pack_file_key(&packed)).ok_or_else(|| format!("ONNX packed file '{file}' has no readable payload"))?;
                Some(packed_bytes(&index, &name, file)?)
            }
            None => None,
        };
        payloads.push(ModelPayload { definition: definition.clone(), bytes });
    }

    let root_rows = root_rows_of(call, &input, &root_key);
    let resolver = PathResolver::new(&input.tables, &linked);
    let dll = runtime_path(ctx)?;
    let predictions = run_bundle(&dll, &preprocessor_bytes, &metadata.preprocessor_output, &metadata.inputs, &input_bindings, &metadata.categorical_missing, &root_rows, &payloads, &resolver)?;
    let strength = strength_of(&config, "ONNX delta strength must be a finite number")?;
    let output = apply_predictions(&ApplyRequest {
        input: &input.tables,
        root_table_name: &root_table_name,
        models: &metadata.models,
        bindings: &output_bindings,
        predictions: &predictions,
        linked: &linked,
        collision: &collision,
        strength,
        clone_identity: &clone_identity(ctx, call.node_id),
        reuse_existing_keys: !matches!(config.get("reuseExistingKeys"), Some(Json::Bool(false))),
    })?;
    let _ = chunk_rows;
    Ok(tables_result(output, input.source_files.clone()))
}
