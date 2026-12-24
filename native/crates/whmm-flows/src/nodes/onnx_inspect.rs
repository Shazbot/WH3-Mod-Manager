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

/// `test/onnxPackInspection.node.test.ts`.
#[cfg(test)]
mod tests {
    use super::*;
    use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};

    const SCHEMAS: &str = r#"{"main_units_tables":[{"version":1,"fields":[{"name":"old","field_type":"I32"}]},
        {"version":2,"fields":[{"name":"value","field_type":"F32"},{"name":"weapon","field_type":"StringU8","is_reference":["weapons_tables","key"]},{"name":"é","field_type":"I32"}]}],
        "weapons_tables":[{"version":1,"fields":[{"name":"key","field_type":"StringU8","is_key":true}]}]}"#;
    const MODELS: &str = r#"{"delta_main_units__value":{"constant":2},"weapons__key":{"file":"test.onnx"}}"#;
    const PREPROCESSOR: &str = r#"{"inputs":[{"name":"main_units__value","type":"float32"},{"name":"is_ranged","type":"float32"},{"name":"weapons__key","type":"string"}],"categorical_missing":"","output":"features"}"#;

    /// A hand-encoded model (`test/helpers/onnxTinyModel.ts`): one Sigmoid node, float32 [batch, 4] in and out.
    fn tiny_sigmoid_model() -> Vec<u8> {
        fn varint(mut value: usize, out: &mut Vec<u8>) {
            while value > 0x7f {
                out.push((value & 0x7f) as u8 | 0x80);
                value >>= 7;
            }
            out.push(value as u8);
        }
        fn bytes(number: usize, body: &[u8]) -> Vec<u8> {
            let mut out = Vec::new();
            varint(number * 8 + 2, &mut out);
            varint(body.len(), &mut out);
            out.extend_from_slice(body);
            out
        }
        fn int(number: usize, value: usize) -> Vec<u8> {
            let mut out = Vec::new();
            varint(number * 8, &mut out);
            varint(value, &mut out);
            out
        }
        let value_info = |name: &str| {
            let shape = [bytes(1, &bytes(2, b"batch")), bytes(1, &int(1, 4))].concat();
            let tensor = [int(1, 1), bytes(2, &shape)].concat();
            [bytes(1, name.as_bytes()), bytes(2, &bytes(1, &tensor))].concat()
        };
        let node = [bytes(1, b"x"), bytes(2, b"y"), bytes(4, b"Sigmoid")].concat();
        let graph = [bytes(1, &node), bytes(2, b"tiny"), bytes(11, &value_info("x")), bytes(12, &value_info("y"))].concat();
        [int(1, 8), bytes(7, &graph), bytes(8, &int(2, 13))].concat()
    }

    fn bundle(models_manifest: &str) -> BundlePaths {
        BundlePaths {
            models_directory: "onnx_models".to_string(),
            models_manifest_path: models_manifest.to_string(),
            preprocessor_manifest_path: "onnx_models/preprocessor.json".to_string(),
            preprocessor_model_path: "onnx_models/preprocessor.onnx".to_string(),
        }
    }

    #[test]
    fn a_pack_is_inspected_for_the_editor_and_unsafe_paths_are_refused() {
        let dir = std::env::temp_dir().join(format!("whmm-onnx-inspect-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pack = dir.join("fixture.pack").to_string_lossy().into_owned();
        let entry = |name: &str, data: Vec<u8>| PackWriteEntry::buffer(name, data, false);
        let entries = [
            entry("onnx_models\\models.json", MODELS.into()),
            entry("onnx_models\\preprocessor.json", PREPROCESSOR.into()),
            entry("onnx_models\\main_units__value.ONNX", tiny_sigmoid_model()),
        ];
        let metadata = PackWriteMetadata {
            game: PackGame::Wh3, byte_mask: 3, ref_file_count: 0, header_buffer: [255, 255, 255, 127],
            dependencies: Vec::new(), dependency_bytes: None, trailing_bytes: None, pack_type: None,
        };
        write_raw_pack(&pack, &entries, &metadata).unwrap();
        let schema = Schema::build(&Json::parse(SCHEMAS).unwrap(), &Json::parse(r#"{"main_units_tables":2}"#).unwrap());
        let inspect = |mode: InspectMode<'_>| inspect_pack(&pack, "wh3", &schema, "main_units_tables", mode);

        let paths = bundle("onnx_models/models.json");
        let answer = inspect(InspectMode::Bundle(&paths)).unwrap();
        assert_eq!((&answer["success"], &answer["mode"], &answer["errors"]), (&json!(true), &json!("bundle"), &json!([])));
        assert_eq!(answer["preprocessorModelPath"], "onnx_models/preprocessor.onnx");
        let ids = |list: &Value| list.as_array().unwrap().iter().map(|o| o["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        // The version the game's defaults name (2), not the older one.
        let candidates = &answer["bindingCandidates"];
        assert_eq!(ids(&candidates["columns"]).len(), 4);
        assert!(!ids(&candidates["columns"]).iter().any(|id| id.contains("|old|")));
        assert_eq!(candidates["references"].as_array().unwrap().len(), 1);
        assert_eq!(candidates["references"][0]["column"], "key");
        let inputs = answer["inputs"].as_array().unwrap();
        assert_eq!(inputs[0]["defaultBinding"], json!({"kind": "column", "tableName": "main_units_tables", "column": "value", "path": []}));
        assert_eq!(inputs[1]["defaultBinding"], json!({"kind": "unresolved", "reason": "Set this input explicitly"}));
        assert_eq!(inputs[1]["options"], candidates["references"]);
        assert_eq!((&inputs[2]["type"], &inputs[2]["defaultBinding"]["column"]), (&json!("string"), &json!("key")));
        assert_eq!(inputs[2]["defaultBinding"]["path"].as_array().unwrap().len(), 1);
        assert_eq!(answer["models"][0]["constant"].as_f64(), Some(2.0));
        assert_eq!(answer["models"][0]["defaultBinding"]["mode"], "delta");
        assert_eq!(answer["models"][1]["file"], "test.onnx");
        assert_eq!(answer["warnings"], json!(["'delta_main_units__value' uses a constant prediction"]));

        let missing = bundle("missing.json");
        assert_eq!(inspect(InspectMode::Bundle(&missing)).unwrap_err(), "Source pack is missing 'missing.json'");
        for unsafe_path in ["../x.onnx", "/x.onnx", "c:\\x.onnx", "a/../x.onnx", ""] {
            let error = inspect(InspectMode::Standalone { model_path: unsafe_path, runtime_path: None }).unwrap_err();
            assert_eq!(error, "Standalone model path must be a safe relative packed-file path", "{unsafe_path:?}");
            let paths = bundle(unsafe_path);
            assert_eq!(inspect(InspectMode::Bundle(&paths)).unwrap_err(), "modelsManifestPath must be a relative packed-file path");
        }

        // Standalone inspection runs the model in the library `onnxruntime-node` ships (Windows checkout with packages).
        let runtime = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../node_modules/onnxruntime-node/bin/napi-v6/win32/x64/onnxruntime.dll");
        if cfg!(windows) && runtime.is_file() {
            let runtime = runtime.to_string_lossy().into_owned();
            let answer = inspect(InspectMode::Standalone {
                model_path: "onnx_models/main_units__value.onnx",
                runtime_path: Some(&runtime),
            })
            .unwrap();
            assert_eq!((&answer["mode"], &answer["errors"]), (&json!("standalone"), &json!([])));
            assert_eq!(answer["inputs"][0]["width"], 4);
            assert_eq!(answer["outputs"][0]["shape"], json!(["batch", 4]));
            assert_eq!(answer["defaultOutput"], json!({"tableName": "main_units_tables", "column": "value", "paths": [[]]}));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
