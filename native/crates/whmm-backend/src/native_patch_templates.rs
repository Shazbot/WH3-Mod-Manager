//! Main-process listing of Native Patch flow templates in pack-file order.
use std::fs::File;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use specta_typescript::Unknown;
use whmm_core::js::cmp_utf16;
use whmm_core::pack::{read_pack_index_from, resolve_path, PackGame, DEFAULT_MAX_INDEX_BYTES};
use whmm_native_patches::decode::{read_native_patch_pack_entry, PackedFile};
use whmm_native_patches::template::{parse_template, Template};

use crate::backend::CommandContext;
use crate::error::CommandError;

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativePatchTemplatesArgs {
    pub pack_path: String,
    pub game: String,
}

#[derive(Serialize, specta::Type)]
pub struct NativePatchTemplatesResult {
    pub engine: String,
    #[specta(type = Unknown)]
    pub result: Value,
}

fn describe_template(path: String, template: Template) -> Value {
    let scalars: Vec<Value> = template.scalars.iter().map(|(id, parameter_id)| {
        let parameter = template.parameter(parameter_id).expect("validated scalar parameter");
        let mut scalar = json!({ "id": id, "parameter": parameter_id });
        for field in ["type", "default", "min", "max", "capacity", "max_key_bytes"] {
            if let Some(value) = parameter.get(field) {
                scalar[field] = json!(value);
            }
        }
        scalar
    }).collect();
    let tables: Vec<Value> = template.tables.iter().map(|table| {
        let parameter = template.parameter(&table.parameter).expect("validated table parameter");
        json!({
            "id": table.id, "table_name": table.table_name, "parameter": table.parameter,
            "max_rows": table.max_rows, "group_by": table.group_by, "value_column": table.value_column,
            "provider_merge": "identical_by_group",
            "columns": parameter.get("columns").map(|columns| json!(columns)).unwrap_or_else(|| json!([])),
        })
    }).collect();
    json!({
        "path": path, "id": template.id, "version": template.version, "name": template.name,
        "fingerprint": template.fingerprint, "scalars": scalars, "tables": tables,
    })
}

fn list_templates(pack_path: &str, game: PackGame) -> Result<Value, String> {
    let mut templates = Vec::new();
    let mut errors = Vec::new();
    // readPack treats an initial open failure as an empty pack.
    if let Ok(file) = File::open(pack_path) {
        let metadata = file.metadata().map_err(|error| error.to_string())?;
        if !metadata.is_file() {
            return Err(format!("Invalid pack {pack_path}: path is not a regular file"));
        }
        let index = read_pack_index_from(&file, metadata.len(), pack_path, resolve_path(pack_path), game, DEFAULT_MAX_INDEX_BYTES)
            .map_err(|error| error.0)?;
        for entry in index.entries {
            let path = entry.name.replace('\\', "/");
            let name = path.trim_start_matches('/').to_ascii_lowercase();
            let matches = name.strip_prefix("whmm_patch_templates/")
                .and_then(|name| name.strip_suffix(".wh3patchtemplate.json"))
                .is_some_and(|stem| !stem.is_empty() && !stem.contains(['\n', '\r', '\u{2028}', '\u{2029}']));
            if !matches {
                continue;
            }
            let packed = PackedFile {
                name: entry.name, file_size: f64::from(entry.file_size),
                start_pos: entry.start_pos as f64, is_compressed: entry.is_compressed,
            };
            match read_native_patch_pack_entry(pack_path, &packed, 8.0 * 1024.0 * 1024.0, None)
                .and_then(|bytes| parse_template(&bytes))
            {
                Ok(template) => templates.push((path.clone(), describe_template(path, template))),
                Err(error) => errors.push(json!({ "path": packed.name, "error": error })),
            }
        }
    }
    templates.sort_by(|(first, _), (second, _)| cmp_utf16(first, second));
    let templates: Vec<Value> = templates.into_iter().map(|(_, template)| template).collect();
    Ok(json!({ "success": true, "templates": templates, "errors": errors }))
}

#[specta::specta]
pub async fn native_patches_list_flow_templates(ctx: CommandContext, args: NativePatchTemplatesArgs) -> Result<NativePatchTemplatesResult, CommandError> {
    let game = PackGame::from_id(&args.game).ok_or_else(|| CommandError::invalid_args(format!("Unknown pack game: {}", args.game)))?;
    ctx.backend().spawn_cpu(move || {
        let result = list_templates(&args.pack_path, game).unwrap_or_else(|error| json!({ "success": false, "error": error }));
        NativePatchTemplatesResult { engine: "rust".to_owned(), result }
    }).await
}
