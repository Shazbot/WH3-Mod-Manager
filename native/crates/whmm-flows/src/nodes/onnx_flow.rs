//! `src/nodeGraph/onnxFlow.ts` for the ONNX node: bundle manifests, the schema reference graph and the forward paths over it,
//! input/output binding inference and validation, input values, and how a prediction is combined with a stored value and
//! written back. Everything keeps the order of the JavaScript `Map`s, `Set`s and object keys it replaces.
use std::collections::HashMap;

use whmm_core::js::lower;

use crate::js_coerce::{js_trim, string_to_number};
use crate::json::Json;

type Res<T> = Result<T, String>;

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinStep {
    pub table_name: String,
    pub column: String,
    pub target_table: String,
    pub target_column: String,
}

impl JoinStep {
    pub fn from_json(value: &Json) -> JoinStep {
        let text = |key: &str| value.get(key).map(Json::to_js_string).unwrap_or_else(|| "undefined".to_string());
        JoinStep { table_name: text("tableName"), column: text("column"), target_table: text("targetTable"), target_column: text("targetColumn") }
    }
}

/// `OnnxInputBinding`.
#[derive(Clone, Debug)]
pub enum Binding {
    Column { table_name: String, column: String, path: Vec<JoinStep>, missing_as_nan: bool },
    ColumnPresent { table_name: String, column: String, path: Vec<JoinStep> },
    Constant(Json),
    ReferencePresent { table_name: String, path: Vec<JoinStep> },
    Unresolved { reason: Option<String> },
}

const MISSING_PATH: &str = "Cannot read properties of undefined (reading 'length')";

fn path_of(value: &Json) -> Res<Vec<JoinStep>> {
    match value.get("path") {
        Some(Json::Arr(steps)) => Ok(steps.iter().map(JoinStep::from_json).collect()),
        _ => Err(MISSING_PATH.to_string()),
    }
}

impl Binding {
    /// A binding as the configuration holds it. A kind that is not one of the five, or a missing `path`, is the TypeError
    /// the first read of `binding.path` raises in TypeScript.
    pub fn from_json(value: &Json) -> Res<Binding> {
        let text = |key: &str| value.get(key).map(Json::to_js_string).unwrap_or_else(|| "undefined".to_string());
        match value.get("kind").and_then(Json::as_str) {
            Some("column") => Ok(Binding::Column {
                table_name: text("tableName"),
                column: text("column"),
                path: path_of(value)?,
                missing_as_nan: value.get("missingAsNaN").is_some_and(Json::is_truthy),
            }),
            Some("column-present") => Ok(Binding::ColumnPresent { table_name: text("tableName"), column: text("column"), path: path_of(value)? }),
            Some("constant") => Ok(Binding::Constant(value.get("value").cloned().unwrap_or(Json::Null))),
            Some("reference-present") => Ok(Binding::ReferencePresent { table_name: text("tableName"), path: path_of(value)? }),
            Some("unresolved") => Ok(Binding::Unresolved { reason: value.get("reason").filter(|reason| reason.is_truthy()).map(Json::to_js_string) }),
            _ => Err(MISSING_PATH.to_string()),
        }
    }

    pub fn path(&self) -> Option<&[JoinStep]> {
        match self {
            Binding::Column { path, .. } | Binding::ColumnPresent { path, .. } | Binding::ReferencePresent { path, .. } => Some(path),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PreprocessorInput {
    pub name: String,
    pub is_string: bool,
}

#[derive(Clone, Debug)]
pub struct ModelDefinition {
    pub key: String,
    pub file: Option<String>,
    pub constant: Option<f64>,
    pub default_table_name: String,
    pub default_column: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OutputMode {
    Delta,
    Add,
    Replace,
}

#[derive(Clone, Debug)]
pub struct OutputBinding {
    pub enabled: bool,
    pub table_name: String,
    pub column: String,
    pub path: Vec<JoinStep>,
    pub mode: OutputMode,
    pub strength: Option<Json>,
    pub round_prediction: bool,
}

pub struct BundleMetadata {
    pub inputs: Vec<PreprocessorInput>,
    pub categorical_missing: String,
    pub preprocessor_output: String,
    pub models: Vec<ModelDefinition>,
}

// ---------------------------------------------------------------------------------------------------------------
// Packed-file paths

pub fn normalize_pack_path(value: &str) -> String {
    let replaced = value.replace('\\', "/");
    replaced.trim_matches('/').to_string()
}

pub fn is_safe_pack_path(value: &str) -> bool {
    let raw = js_trim(value).replace('\\', "/");
    let drive = {
        let mut chars = raw.chars();
        matches!((chars.next(), chars.next()), (Some(letter), Some(':')) if letter.is_ascii_alphabetic())
    };
    if raw.starts_with('/') || drive || raw.contains('\0') {
        return false;
    }
    let normalized = normalize_pack_path(&raw);
    !normalized.is_empty() && normalized.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}

pub fn join_pack_path(directory: &str, file: &str) -> Res<String> {
    if (!js_trim(directory).is_empty() && !is_safe_pack_path(directory)) || !is_safe_pack_path(file) {
        let shown: Vec<&str> = [directory, file].into_iter().filter(|part| !part.is_empty()).collect();
        return Err(format!("Unsafe ONNX packed-file path: {}", shown.join("/")));
    }
    let result: Vec<String> = [normalize_pack_path(directory), normalize_pack_path(file)].into_iter().filter(|part| !part.is_empty()).collect();
    let result = result.join("/");
    if !is_safe_pack_path(&result) {
        return Err(format!("Unsafe ONNX packed-file path: {result}"));
    }
    Ok(result.replace('/', "\\"))
}

pub struct BundlePaths {
    pub models_directory: String,
    pub models_manifest_path: String,
    pub preprocessor_manifest_path: String,
    pub preprocessor_model_path: String,
}

pub fn validate_bundle_paths(paths: &BundlePaths) -> Res<()> {
    for (label, value) in [
        ("modelsDirectory", &paths.models_directory),
        ("modelsManifestPath", &paths.models_manifest_path),
        ("preprocessorManifestPath", &paths.preprocessor_manifest_path),
        ("preprocessorModelPath", &paths.preprocessor_model_path),
    ] {
        if label == "modelsDirectory" && js_trim(value).is_empty() {
            continue;
        }
        if !is_safe_pack_path(value) {
            return Err(format!("{label} must be a relative packed-file path"));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// Manifests

pub(super) fn parse_table_and_column(name: &str) -> Option<(String, String)> {
    let separator = name.find("__")?;
    let units = name.encode_utf16().count();
    let separator_units = name[..separator].encode_utf16().count();
    if separator_units < 1 || separator_units + 2 >= units {
        return None;
    }
    Some((name[..separator].to_string(), name[separator + 2..].to_string()))
}

pub struct ModelTarget {
    pub table_name: String,
    pub column: String,
}

pub fn parse_model_target(key: &str) -> Res<ModelTarget> {
    let normalized = key.strip_prefix("delta_").unwrap_or(key);
    let Some((alias, column)) = parse_table_and_column(normalized) else { return Err(format!("Model key '{key}' must use the table__column form")) };
    let bare = {
        let lowered = lower(&alias);
        if lowered.ends_with("_tables") { alias[..alias.len() - "_tables".len()].to_string() } else { alias.clone() }
    };
    if bare.is_empty() {
        return Err(format!("Model key '{key}' has an invalid table name"));
    }
    Ok(ModelTarget { table_name: format!("{bare}_tables"), column })
}

pub fn parse_bundle_metadata(models_text: &str, preprocessor_text: &str) -> Res<BundleMetadata> {
    let models = Json::parse(models_text).map_err(|error| format!("Invalid models manifest JSON: {error}"))?;
    let preprocessor = Json::parse(preprocessor_text).map_err(|error| format!("Invalid preprocessor manifest JSON: {error}"))?;
    let is_record = |value: &Json| matches!(value, Json::Obj(_));
    if !is_record(&models) || !is_record(&preprocessor) {
        return Err("ONNX manifests must contain JSON objects".to_string());
    }
    let Some(raw_inputs) = preprocessor.get("inputs").and_then(Json::as_arr) else { return Err("preprocessor.inputs must be an array".to_string()) };
    let mut inputs: Vec<PreprocessorInput> = Vec::new();
    for (index, item) in raw_inputs.iter().enumerate() {
        let name = item.get("name").and_then(Json::as_str).filter(|name| !js_trim(name).is_empty());
        let Some(name) = name.filter(|_| is_record(item)) else { return Err(format!("preprocessor.inputs[{index}] must have a non-empty name")) };
        let kind = item.get("type").and_then(Json::as_str);
        if kind != Some("float32") && kind != Some("string") {
            return Err(format!("preprocessor.inputs[{index}].type must be float32 or string"));
        }
        if inputs.iter().any(|existing| existing.name == name) {
            return Err(format!("Duplicate preprocessor input '{name}'"));
        }
        inputs.push(PreprocessorInput { name: name.to_string(), is_string: kind == Some("string") });
    }
    if inputs.is_empty() {
        return Err("preprocessor.inputs must not be empty".to_string());
    }
    let Some(categorical_missing) = preprocessor.get("categorical_missing").and_then(Json::as_str) else {
        return Err("preprocessor.categorical_missing must be a string".to_string());
    };
    let Some(output) = preprocessor.get("output").and_then(Json::as_str).filter(|output| !output.is_empty()) else {
        return Err("preprocessor.output must be a non-empty string".to_string());
    };

    let mut definitions: Vec<ModelDefinition> = Vec::new();
    let Json::Obj(entries) = &models else { return Err("ONNX manifests must contain JSON objects".to_string()) };
    let ordered = crate::nodes::nativepatch::jsonparse::js_property_order(entries.iter().map(|(key, value)| (key.clone(), value.clone())).collect());
    for (key, value) in ordered.iter() {
        let target = parse_model_target(key)?;
        if !is_record(value) {
            return Err(format!("Model '{key}' must be an object"));
        }
        let file_text = value.get("file").and_then(Json::as_str).filter(|file| !js_trim(file).is_empty());
        let constant = value.get("constant").and_then(|constant| match constant {
            Json::Num(number) if number.is_finite() => Some(*number),
            _ => None,
        });
        if file_text.is_some() == constant.is_some() {
            return Err(format!("Model '{key}' must define exactly one of file or constant"));
        }
        let mut file = None;
        if let Some(text) = file_text {
            if !is_safe_pack_path(text) {
                return Err(format!("Model '{key}' has an unsafe file path"));
            }
            file = Some(normalize_pack_path(text));
        }
        definitions.push(ModelDefinition { key: key.clone(), file, constant, default_table_name: target.table_name, default_column: target.column });
    }
    if definitions.is_empty() {
        return Err("models manifest must contain at least one output".to_string());
    }
    Ok(BundleMetadata { inputs, categorical_missing: categorical_missing.to_string(), preprocessor_output: output.to_string(), models: definitions })
}

// ---------------------------------------------------------------------------------------------------------------
// The schema graph

pub fn normalize_schema_table_name(name: &str) -> String {
    let mut text = name;
    let lowered_head: String = name.chars().take(3).collect::<String>().to_ascii_lowercase();
    if lowered_head.len() == 3 && lowered_head.starts_with("db") && matches!(name.as_bytes().get(2), Some(b'\\') | Some(b'/')) {
        text = &name[3..];
    }
    let end = text.find(['\\', '/']).unwrap_or(text.len());
    lower(&text[..end])
}

/// One table of the schema after `selectOnnxSchemaVersions`: its versions' JSON.
pub struct Schema {
    tables: Vec<(String, Vec<Json>)>,
    names: HashMap<String, String>,
    outgoing: HashMap<String, Vec<JoinStep>>,
    incoming: HashMap<String, Vec<String>>,
}

impl Schema {
    /// `selectOnnxSchemaVersions(schema, defaultVersions)` and the graph over it.
    pub fn build(schemas: &Json, default_versions: &Json) -> Schema {
        let mut tables: Vec<(String, Vec<Json>)> = Vec::new();
        if let Json::Obj(object) = schemas {
            for (name, versions) in object.iter() {
                let list: Vec<Json> = versions.as_arr().cloned().unwrap_or_default();
                let bare = {
                    let lowered: String = name.chars().take(3).collect::<String>().to_ascii_lowercase();
                    if lowered.starts_with("db") && lowered.len() == 3 && matches!(name.as_bytes().get(2), Some(b'\\') | Some(b'/')) { &name[3..] } else { name.as_str() }
                };
                let wanted = default_versions.get(bare).filter(|value| !matches!(value, Json::Null));
                let selected = wanted.and_then(|wanted| list.iter().find(|version| version.get("version").is_some_and(|actual| actual == wanted)).cloned());
                tables.push((name.clone(), selected.map(|version| vec![version]).unwrap_or(list)));
            }
        }
        let mut graph = Schema { tables, names: HashMap::new(), outgoing: HashMap::new(), incoming: HashMap::new() };
        for (name, _) in &graph.tables {
            graph.names.insert(normalize_schema_table_name(name), name.clone());
        }
        let names = graph.names.clone();
        let mut outgoing: HashMap<String, Vec<JoinStep>> = HashMap::new();
        let mut incoming: HashMap<String, Vec<String>> = HashMap::new();
        for (name, versions) in &graph.tables {
            let mut edges: Vec<(String, JoinStep)> = Vec::new();
            for version in versions {
                for field in version.get("fields").and_then(Json::as_arr).map(Vec::as_slice).unwrap_or(&[]) {
                    let Some(reference) = field.get("is_reference").and_then(Json::as_arr) else { continue };
                    let (Some(table), Some(column)) = (reference.first().filter(|value| value.is_truthy()), reference.get(1).filter(|value| value.is_truthy())) else { continue };
                    let Some(target_table) = names.get(&normalize_schema_table_name(&table.to_js_string())) else { continue };
                    let step = JoinStep {
                        table_name: name.clone(),
                        column: field.get("name").map(Json::to_js_string).unwrap_or_default(),
                        target_table: target_table.clone(),
                        target_column: column.to_js_string(),
                    };
                    let key = format!("{}\0{}\0{}", step.column, step.target_table, step.target_column);
                    match edges.iter_mut().find(|(existing, _)| *existing == key) {
                        Some(slot) => slot.1 = step.clone(),
                        None => edges.push((key, step.clone())),
                    }
                    let parents = incoming.entry(target_table.clone()).or_default();
                    if !parents.contains(name) {
                        parents.push(name.clone());
                    }
                }
            }
            outgoing.insert(name.clone(), edges.into_iter().map(|(_, step)| step).collect());
        }
        graph.outgoing = outgoing;
        graph.incoming = incoming;
        graph
    }

    pub(super) fn key_of(&self, table: &str) -> Option<&String> {
        self.names.get(&normalize_schema_table_name(table))
    }

    pub fn table_keys(&self) -> impl Iterator<Item = &String> {
        self.tables.iter().map(|(name, _)| name)
    }

    /// `schema[key]?.[0]?.fields`.
    pub fn fields_of(&self, table: &str) -> &[Json] {
        let Some(key) = self.key_of(table) else { return &[] };
        self.tables.iter().find(|(name, _)| name == key).and_then(|(_, versions)| versions.first()).and_then(|version| version.get("fields")).and_then(Json::as_arr).map(Vec::as_slice).unwrap_or(&[])
    }

    /// `Object.keys(schema).find(name => normalize(name) === normalize(table))`.
    pub fn find_name(&self, table: &str) -> Option<&String> {
        let wanted = normalize_schema_table_name(table);
        self.tables.iter().map(|(name, _)| name).find(|name| normalize_schema_table_name(name) == wanted)
    }

    fn forward_edges(&self, table: &str) -> &[JoinStep] {
        self.key_of(table).and_then(|key| self.outgoing.get(key)).map(Vec::as_slice).unwrap_or(&[])
    }

    /// `findOnnxForwardPaths`: at most two paths are looked for (a second one already makes a path ambiguous).
    pub fn forward_paths(&self, root_table: &str, target_table: &str, max_depth: usize, shortest_only: bool) -> Vec<Vec<JoinStep>> {
        let (Some(root), Some(target)) = (self.key_of(root_table).cloned(), self.key_of(target_table).cloned()) else { return Vec::new() };
        if root == target {
            return vec![Vec::new()];
        }
        let mut distance: HashMap<String, usize> = HashMap::new();
        distance.insert(target.clone(), 0);
        let mut queue = vec![target.clone()];
        let mut at = 0;
        while at < queue.len() {
            let current = queue[at].clone();
            at += 1;
            let depth = distance[&current];
            if depth >= max_depth {
                continue;
            }
            for parent in self.incoming.get(&current).map(Vec::as_slice).unwrap_or(&[]) {
                if distance.contains_key(parent) {
                    continue;
                }
                distance.insert(parent.clone(), depth + 1);
                queue.push(parent.clone());
            }
        }
        let Some(root_distance) = distance.get(&root).copied() else { return Vec::new() };
        let path_limit = if shortest_only { root_distance } else { max_depth };
        let mut results: Vec<Vec<JoinStep>> = Vec::new();
        let target_normalized = normalize_schema_table_name(&target);
        let mut seen = vec![normalize_schema_table_name(&root)];
        self.visit(&root, &[], &mut seen, &distance, path_limit, &target_normalized, &mut results);
        results
    }

    #[allow(clippy::too_many_arguments)]
    fn visit(&self, current: &str, path: &[JoinStep], seen: &mut Vec<String>, distance: &HashMap<String, usize>, path_limit: usize, target: &str, results: &mut Vec<Vec<JoinStep>>) {
        if path.len() >= path_limit || results.len() > 1 {
            return;
        }
        for edge in self.forward_edges(current) {
            let next = normalize_schema_table_name(&edge.target_table);
            if seen.contains(&next) {
                continue;
            }
            let Some(remaining) = distance.get(&edge.target_table) else { continue };
            if path.len() + 1 + remaining > path_limit {
                continue;
            }
            let mut next_path = path.to_vec();
            next_path.push(edge.clone());
            if next == target {
                results.push(next_path);
                if results.len() > 1 {
                    return;
                }
                continue;
            }
            seen.push(next);
            self.visit(&edge.target_table, &next_path, seen, distance, path_limit, target, results);
            seen.pop();
        }
    }

    pub fn shortest_forward_paths(&self, root_table: &str, target_table: &str) -> Vec<Vec<JoinStep>> {
        self.forward_paths(root_table, target_table, 8, true)
    }

    /// `inferOnnxInputBinding(...).defaultBinding`.
    pub fn infer_input_binding(&self, input_name: &str, root_table: &str) -> Binding {
        let Some((alias, column)) = parse_table_and_column(input_name).filter(|_| input_name != "is_ranged") else {
            return Binding::Unresolved { reason: Some("Set this input explicitly".to_string()) };
        };
        let Some(table_name) = self.names.get(&lower(&format!("{alias}_tables"))).cloned() else {
            return Binding::Unresolved { reason: Some(format!("No schema table matches '{alias}'")) };
        };
        let paths = self.shortest_forward_paths(root_table, &table_name);
        let has_field = self.fields_of(&table_name).iter().any(|field| field.get("name").and_then(Json::as_str) == Some(column.as_str()));
        if has_field && paths.len() == 1 {
            return Binding::Column { table_name, column, path: paths.into_iter().next().unwrap(), missing_as_nan: false };
        }
        let reason = if !has_field {
            format!("Column '{column}' does not exist in {table_name}")
        } else if paths.len() > 1 {
            format!("More than one shortest forward reference path reaches {table_name}")
        } else {
            format!("No forward reference path reaches {table_name}")
        };
        Binding::Unresolved { reason: Some(reason) }
    }

    /// `inferOnnxOutputBinding`.
    pub fn infer_output_binding(&self, model: &ModelDefinition, root_table: &str) -> OutputBinding {
        let mut paths = self.shortest_forward_paths(root_table, &model.default_table_name);
        OutputBinding {
            enabled: true,
            table_name: model.default_table_name.clone(),
            column: model.default_column.clone(),
            path: if paths.len() == 1 { paths.remove(0) } else { Vec::new() },
            mode: if model.key.starts_with("delta_") { OutputMode::Delta } else { OutputMode::Replace },
            strength: None,
            round_prediction: false,
        }
    }

    /// `isValidOnnxForwardPath`.
    pub fn is_valid_forward_path(&self, path: &[JoinStep], root_table: &str, target_table: &str) -> bool {
        let mut current = self.find_name(root_table).cloned();
        let target = self.find_name(target_table).cloned();
        let (Some(start), Some(target)) = (current.clone(), target) else { return false };
        if path.is_empty() {
            return normalize_schema_table_name(&start) == normalize_schema_table_name(&target);
        }
        for step in path {
            let Some(here) = &current else { return false };
            if normalize_schema_table_name(here) != normalize_schema_table_name(&step.table_name) {
                return false;
            }
            let valid = self.forward_edges(here).iter().any(|edge| {
                edge.column == step.column
                    && normalize_schema_table_name(&edge.target_table) == normalize_schema_table_name(&step.target_table)
                    && edge.target_column == step.target_column
            });
            if !valid {
                return false;
            }
            current = self.find_name(&step.target_table).cloned();
            if current.is_none() {
                return false;
            }
        }
        current.is_some_and(|current| normalize_schema_table_name(&current) == normalize_schema_table_name(&target))
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Values

/// `resolveOnnxBindingValue`'s result.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Number(f64),
    Text(String),
}

impl Value {
    /// `String(value)`.
    pub fn to_text(&self) -> String {
        match self {
            Value::Number(number) => Json::Num(*number).to_js_string(),
            Value::Text(text) => text.clone(),
        }
    }

    /// `Number(value)`.
    pub fn to_number(&self) -> f64 {
        match self {
            Value::Number(number) => *number,
            Value::Text(text) => string_to_number(text),
        }
    }
}

/// `Some(Some(text))`: the path reached a row and the cell has a value; `Some(None)`: the row has no such cell; `None`: no row.
pub type Lookup<'a> = dyn FnMut(&[JoinStep], &str) -> Option<Option<String>> + 'a;

/// `resolveOnnxBindingValue`. `lookup` is `resolvedRow?.find(cell => cell.name === column)?.resolvedKeyValue` for the row the
/// path leads to (`None` when the path leads nowhere); `reaches` says whether a path leads to a row.
pub fn resolve_binding_value(
    binding: Option<&Binding>,
    is_string: bool,
    categorical_missing: &str,
    lookup: &mut Lookup<'_>,
) -> Res<Value> {
    let missing = if is_string {
        Value::Text(categorical_missing.to_string())
    } else if matches!(binding, Some(Binding::Column { missing_as_nan: true, .. })) {
        Value::Number(f64::NAN)
    } else {
        Value::Number(0.0)
    };
    let binding = match binding {
        None => return Err("An ONNX input binding is unresolved".to_string()),
        Some(Binding::Unresolved { reason }) => return Err(reason.clone().unwrap_or_else(|| "An ONNX input binding is unresolved".to_string())),
        Some(binding) => binding,
    };
    match binding {
        Binding::Constant(value) => {
            if is_string {
                return Ok(Value::Text(value.to_js_string()));
            }
            let numeric = match value {
                Json::Num(number) => *number,
                other => string_to_number(&other.to_js_string()),
            };
            if !numeric.is_finite() {
                return Err(format!("Constant '{}' is not a finite number", value.to_js_string()));
            }
            Ok(Value::Number(numeric))
        }
        Binding::ReferencePresent { path, .. } => Ok(Value::Number(if lookup(path, "").is_some() { 1.0 } else { 0.0 })),
        Binding::Column { path, column, .. } | Binding::ColumnPresent { path, column, .. } => {
            let found = lookup(path, column).flatten();
            if matches!(binding, Binding::ColumnPresent { .. }) {
                return Ok(Value::Number(if found.as_deref().is_none_or(str::is_empty) { 0.0 } else { 1.0 }));
            }
            let Some(value) = found.filter(|value| !value.is_empty()) else { return Ok(missing) };
            if is_string {
                return Ok(Value::Text(value));
            }
            let numeric = string_to_number(&value);
            Ok(Value::Number(if numeric.is_finite() { numeric } else { 0.0 }))
        }
        Binding::Unresolved { .. } => unreachable!(),
    }
}

/// `combineOnnxPrediction`.
pub fn combine_prediction(current_value: &str, prediction: f64, mode: OutputMode, strength: f64) -> Res<f64> {
    if !prediction.is_finite() {
        return Err(format!("ONNX prediction is not finite: {}", Json::Num(prediction).to_js_string()));
    }
    if mode == OutputMode::Replace {
        return Ok(prediction);
    }
    let current = string_to_number(current_value);
    if !current.is_finite() {
        return Err(format!("Target value '{current_value}' is not numeric"));
    }
    let multiplier = if mode == OutputMode::Delta { strength } else { 1.0 };
    let value = current + multiplier * prediction;
    if !value.is_finite() {
        return Err("ONNX result is not finite".to_string());
    }
    Ok(value)
}

/// JavaScript's `Math.round`.
pub fn js_round(value: f64) -> f64 {
    if !value.is_finite() || value.abs() >= 4_503_599_627_370_496.0 {
        return value;
    }
    let floor = value.floor();
    let rounded = if value - floor >= 0.5 { floor + 1.0 } else { floor };
    if rounded == 0.0 && value.is_sign_negative() { -0.0 } else { rounded }
}

/// `formatOnnxPrediction`.
pub fn format_prediction(value: f64, field_type: &str) -> Res<String> {
    if !value.is_finite() {
        return Err("ONNX output must be finite".to_string());
    }
    match field_type {
        "I16" | "I32" | "I64" => Ok(Json::Num(js_round(value)).to_js_string()),
        "Boolean" => {
            let rounded = js_round(value);
            if rounded != 0.0 && rounded != 1.0 {
                return Err(format!("Boolean output {} is outside the range [0, 1]", Json::Num(value).to_js_string()));
            }
            Ok(Json::Num(rounded).to_js_string())
        }
        "F32" | "F64" => Ok(Json::Num(value).to_js_string()),
        other => Err(format!("Cannot write ONNX prediction to {other}")),
    }
}

/// `getOnnxInputUnresolvedIssues`.
pub fn unresolved_issues(inputs: &[PreprocessorInput], bindings: &HashMap<String, Binding>) -> Vec<String> {
    inputs
        .iter()
        .filter_map(|input| match bindings.get(&input.name) {
            None => Some(format!("{}: not assigned", input.name)),
            Some(Binding::Unresolved { reason }) => Some(format!("{}: {}", input.name, reason.clone().unwrap_or_else(|| "unresolved".to_string()))),
            _ => None,
        })
        .collect()
}
