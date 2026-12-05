//! Editor inspection of standalone models and bundle manifests in a pack.
use serde_json::{json, Value};
use whmm_core::pack::{
    PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES,
};

use super::onnx::{inspect_standalone_bytes, pack_file_key};
use super::onnx_flow::{
    is_safe_pack_path, normalize_schema_table_name, parse_bundle_metadata, parse_model_target,
    parse_table_and_column, validate_bundle_paths, Binding, BundlePaths, JoinStep, OutputMode,
    Schema,
};
use crate::json::Json;
use crate::onnx_runtime::Dim;

fn selectable_paths(schema: &Schema, root: &str, table: &str) -> Vec<Vec<JoinStep>> {
    let mut paths = schema.shortest_forward_paths(root, table);
    for path in schema.forward_paths(root, table, 8, false) {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

fn option(table: &str, column: &str, path: &[JoinStep], field_type: Option<&str>) -> Value {
    let steps: Vec<_> = path
        .iter()
        .map(|step| format!("{}.{}", step.table_name, step.column))
        .collect();
    let mut label = format!("{table}.{column}");
    if !steps.is_empty() {
        label.push_str(&format!(" via {}", steps.join(" → ")));
    }
    let mut result = json!({
        "id": format!("{}|{column}|{}", normalize_schema_table_name(table), steps.join(">")),
        "tableName": table, "column": column, "path": path, "label": label,
    });
    if let Some(field_type) = field_type {
        result["fieldType"] = json!(field_type);
    }
    result
}

struct InspectionSchema<'a> {
    schema: &'a Schema,
    root: &'a str,
    references: Vec<Value>,
}

impl InspectionSchema<'_> {
    fn binding_candidates(&self) -> Value {
        let mut columns = Vec::new();
        for table in self.schema.table_keys() {
            let paths = selectable_paths(self.schema, self.root, table);
            if paths.is_empty() {
                continue;
            }
            for field in self.schema.fields_of(table) {
                let Some(kind) = field.get("field_type").and_then(Json::as_str) else {
                    continue;
                };
                if !matches!(
                    kind,
                    "Boolean"
                        | "I16"
                        | "I32"
                        | "I64"
                        | "F32"
                        | "F64"
                        | "ColourRGB"
                        | "StringU8"
                        | "StringU16"
                        | "OptionalStringU8"
                        | "OptionalStringU16"
                ) {
                    continue;
                }
                let Some(column) = field.get("name").and_then(Json::as_str) else {
                    continue;
                };
                columns.extend(
                    paths
                        .iter()
                        .map(|path| option(table, column, path, Some(kind))),
                );
            }
        }
        json!({ "columns": columns, "references": self.references })
    }

    fn input(&self, name: &str, is_string: bool, width: Option<usize>) -> Value {
        let binding = self.schema.infer_input_binding(name, self.root);
        let options: Vec<Value> = match parse_table_and_column(name).filter(|_| name != "is_ranged")
        {
            None => self.references.clone(),
            Some((alias, column)) => self
                .schema
                .key_of(&format!("{alias}_tables"))
                .filter(|table| {
                    self.schema
                        .fields_of(table)
                        .iter()
                        .any(|field| field.get("name").and_then(Json::as_str) == Some(&column))
                })
                .map(|table| {
                    selectable_paths(self.schema, self.root, table)
                        .iter()
                        .map(|path| option(table, &column, path, None))
                        .collect()
                })
                .unwrap_or_default(),
        };
        let default_binding = match binding {
            Binding::Column {
                table_name,
                column,
                path,
                ..
            } => json!({
                "kind": "column", "tableName": table_name, "column": column, "path": path
            }),
            Binding::Unresolved { reason } => json!({ "kind": "unresolved", "reason": reason }),
            _ => unreachable!("schema infers only column and unresolved bindings"),
        };
        let mut input = json!({
            "name": name, "type": if is_string { "string" } else { "float32" },
            "options": options, "defaultBinding": default_binding,
        });
        if let Some(width) = width {
            input["width"] = json!(width);
        }
        input
    }
}

fn inspection_schema<'a>(schema: &'a Schema, root: &'a str) -> InspectionSchema<'a> {
    let mut references = Vec::new();
    for table in schema.table_keys() {
        let paths = schema.forward_paths(root, table, 8, false);
        if paths.first().is_none_or(Vec::is_empty) {
            continue;
        }
        if let Some(column) = schema
            .fields_of(table)
            .iter()
            .find(|field| field.get("is_key").is_some_and(Json::is_truthy))
            .and_then(|field| field.get("name"))
            .and_then(Json::as_str)
        {
            references.extend(paths.iter().map(|path| option(table, column, path, None)));
        }
    }
    InspectionSchema {
        schema,
        root,
        references,
    }
}

fn packed_payload(reader: &PackReader, path: &str) -> Result<Vec<u8>, String> {
    let key = pack_file_key(path);
    let index = reader
        .index()
        .entries
        .iter()
        .rposition(|entry| pack_file_key(&entry.name) == key)
        .ok_or_else(|| format!("Source pack is missing '{path}'"))?;
    reader
        .read_payload(index, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES)
        .map_err(|error| error.0)
}

pub enum InspectMode<'a> {
    Standalone {
        model_path: &'a str,
        runtime_path: Option<&'a str>,
    },
    Bundle(&'a BundlePaths),
}

pub fn inspect_pack(
    pack_path: &str,
    game: &str,
    schema: &Schema,
    root: &str,
    mode: InspectMode<'_>,
) -> Result<Value, String> {
    if pack_path.is_empty() {
        return Err("Choose an ONNX source pack".to_string());
    }
    let game = PackGame::from_id(game).ok_or_else(|| "Unknown game".to_string())?;
    let reader =
        PackReader::open(pack_path, game, DEFAULT_MAX_INDEX_BYTES).map_err(|error| error.0)?;
    let inspect = inspection_schema(schema, root);

    match mode {
        InspectMode::Standalone {
            model_path,
            runtime_path,
        } => {
            if !is_safe_pack_path(model_path) {
                return Err(
                    "Standalone model path must be a safe relative packed-file path".to_string(),
                );
            }
            let bytes = packed_payload(&reader, model_path)?;
            let runtime_path = runtime_path.ok_or_else(|| "ONNX Runtime is not available: onnxruntime-node ships no library for this platform".to_string())?;
            let metadata = inspect_standalone_bytes(runtime_path, &bytes)?;
            let basename = model_path.rsplit(['/', '\\']).next().unwrap_or("");
            let extension = basename.rsplit_once('.');
            let stem = match extension {
                Some((stem, ext)) if ext.eq_ignore_ascii_case("onnx") => stem,
                _ => basename,
            };
            let target = parse_model_target(stem).ok();
            let table = target
                .as_ref()
                .map_or(root, |target| target.table_name.as_str());
            let column = target.as_ref().map_or("", |target| target.column.as_str());
            let inputs: Vec<_> = metadata
                .inputs
                .iter()
                .map(|input| inspect.input(&input.name, input.is_string, Some(input.width)))
                .collect();
            let outputs: Vec<_> = metadata.outputs.iter().map(|output| {
                let shape: Vec<_> = output.shape.iter().map(|dim| match dim {
                    Dim::Fixed(value) => json!(value),
                    Dim::Symbolic(symbol) => json!(symbol),
                }).collect();
                json!({ "name": output.name, "type": if output.is_tensor { &output.type_name } else { "non-tensor" }, "shape": shape })
            }).collect();
            Ok(json!({
                "success": true, "mode": "standalone", "inputs": inputs, "outputs": outputs, "errors": metadata.errors,
                "bindingCandidates": inspect.binding_candidates(),
                "defaultOutput": { "tableName": table, "column": column, "paths": schema.shortest_forward_paths(root, table) }
            }))
        }
        InspectMode::Bundle(paths) => {
            validate_bundle_paths(paths)?;
            let models = packed_payload(&reader, &paths.models_manifest_path)?;
            let preprocessor = packed_payload(&reader, &paths.preprocessor_manifest_path)?;
            let metadata = parse_bundle_metadata(
                &String::from_utf8_lossy(&models),
                &String::from_utf8_lossy(&preprocessor),
            )?;
            let inputs: Vec<_> = metadata
                .inputs
                .iter()
                .map(|input| inspect.input(&input.name, input.is_string, None))
                .collect();
            let mut warnings = Vec::new();
            let models: Vec<_> = metadata.models.iter().map(|model| {
                let binding = schema.infer_output_binding(model, root);
                let mut entry = json!({
                    "key": model.key, "defaultTableName": model.default_table_name, "defaultColumn": model.default_column,
                    "paths": schema.shortest_forward_paths(root, &model.default_table_name),
                    "defaultBinding": {
                        "enabled": binding.enabled, "tableName": binding.table_name, "column": binding.column, "path": binding.path,
                        "mode": if binding.mode == OutputMode::Delta { "delta" } else { "replace" },
                    }
                });
                if let Some(file) = &model.file {
                    entry["file"] = json!(file);
                } else if let Some(constant) = model.constant {
                    entry["constant"] = json!(constant);
                    warnings.push(format!("'{}' uses a constant prediction", model.key));
                }
                entry
            }).collect();
            Ok(json!({
                "success": true, "mode": "bundle", "inputs": inputs, "models": models, "warnings": warnings, "errors": [],
                "preprocessorModelPath": paths.preprocessor_model_path, "bindingCandidates": inspect.binding_candidates(),
            }))
        }
    }
}
