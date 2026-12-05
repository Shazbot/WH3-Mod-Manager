//! Native Patch (`executeNativePatchFlowNode`, `readNativePatchFlowTableSchema` and the template loading around them in
//! `nodeExecutor.ts`; the template, the inputs and the contribution are `src/nativePatches/flowTemplate.ts`).
//!
//! The node reads the template (`whmm_patch_templates/*.wh3patchtemplate.json`) out of the flow-owning pack or an
//! explicitly selected one, turns the rows of its declared table inputs into typed values, and builds one contribution
//! entry `whmm_patch_contributions/v1/<sha256(sourcePack \0 flowFile \0 nodeId)>.wh3patchcontrib.json` that Save Changes
//! writes verbatim (or a launch collects when the node is terminal: S7-6). It refuses to run on data derived from a
//! partial file (`clearWholeSink`), because a terminal contribution skips Save Changes.
//!
//! Known difference: a payload that fails to decompress reports this engine's text, not Node's.
pub(crate) mod hashing;
pub(crate) mod jsonparse;
mod manifest;
mod schema;
mod semver;
mod template;

use std::sync::Arc;

use whmm_core::js::lower;

use self::hashing::sha256_hex;
use self::template::{Payload, Template};
use crate::context::FlowContext;
use crate::data::{FlowData, TableSelectionData};
use crate::executor::NodeCall;
use crate::json::{obj, Json, JsonObject};
use crate::model::{InputData, NodeResult};
use crate::nodes::get_node_config;
use crate::nodes::packops::raw_entry;
use crate::nodes::tables::rows_of;
use crate::paths::{basename, resolve};
use crate::tables::{pack_index, PackIndexEntry, RowCell};

type Res<T> = Result<T, String>;

/// `MAX_NATIVE_PATCH_FLOW_CONTRIBUTION_BYTES`: the largest contribution entry Save Changes keeps from an earlier output.
pub(crate) const MAX_CONTRIBUTION_BYTES: usize = template::MAX_CONTRIBUTION_BYTES;
const MAX_TEMPLATE_BYTES: usize = 8 * 1024 * 1024;
const MAX_TOTAL_PAYLOAD_BYTES: usize = 512 * 1024 * 1024;

struct Loaded {
    config: JsonObject,
    template_pack_path: String,
    pack: Arc<PackIndexEntry>,
    template: Template,
}

/// `normalizePackFilePathKey`.
fn pack_file_key(value: &str) -> String {
    let mut text = value.replace('/', "\\");
    while text.contains("\\\\") {
        text = text.replace("\\\\", "\\");
    }
    lower(text.trim_start_matches('\\').trim())
}

fn normalized_pack_name(value: &str) -> String {
    lower(value.replace('\\', "/").rsplit('/').next().unwrap_or(""))
}

/// `config.field?.trim()`: `None` for a missing or null field; a non-text field throws.
fn trimmed_field(config: &JsonObject, field: &str) -> Res<Option<String>> {
    match config.get(field) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Str(text)) => Ok(Some(text.trim().to_string())),
        Some(_) => Err(format!("config.{field}?.trim is not a function")),
    }
}

fn resolve_template_pack(ctx: &FlowContext, config: &JsonObject) -> Res<String> {
    let selected = trimmed_field(config, "selectedPackName")?.filter(|name| !name.is_empty());
    let owning = ctx.flow_source_pack_path.clone().filter(|path| !path.is_empty());
    let Some(selected) = selected else {
        return owning.ok_or_else(|| "Native Patch needs a flow-owning pack or an explicitly selected template pack".to_string());
    };
    if let (Some(path), Some(name)) = (&owning, ctx.flow_source_pack_name.as_ref().filter(|name| !name.is_empty())) {
        if lower(name) == lower(&selected) {
            return Ok(path.clone());
        }
    }
    let name_key = lower(&selected);
    let file_key = normalized_pack_name(&selected);
    let mut matches: Vec<(String, String)> = Vec::new();
    for pack in &ctx.env.native_patch_packs {
        if lower(&pack.name) != name_key && normalized_pack_name(&pack.path) != file_key {
            continue;
        }
        let resolved = if cfg!(windows) { resolve(&pack.path).replace('\\', "/").to_lowercase() } else { resolve(&pack.path) };
        match matches.iter_mut().find(|(key, _)| *key == resolved) {
            Some(slot) => slot.1 = pack.path.clone(),
            None => matches.push((resolved, pack.path.clone())),
        }
    }
    match matches.len() {
        1 => Ok(matches.remove(0).1),
        0 => Err(format!("Selected template pack '{selected}' is not available in the current enabled packs")),
        _ => Err(format!("Selected template pack name '{selected}' is ambiguous")),
    }
}

/// `readNativePatchPackEntry`: one indexed entry with the bounded-read checks.
pub(crate) fn read_entry(pack: &PackIndexEntry, name: &str, max_decoded: usize, expected: Option<usize>) -> Res<Vec<u8>> {
    let file = pack.files.iter().find(|file| file.name == name).ok_or_else(|| format!("invalid index range for {name} in {}", pack.path))?;
    let max_stored = (MAX_TOTAL_PAYLOAD_BYTES + 1024 * 1024).min(max_decoded + 1024 * 1024);
    if file.file_size as usize > max_stored {
        return Err(format!("stored payload {name} exceeds the bounded read limit ({} bytes)", file.file_size));
    }
    if file.start_pos + u64::from(file.file_size) > pack.file_len {
        return Err(format!("index range for {name} extends beyond {}", pack.path));
    }
    if !file.is_compressed && file.file_size as usize > max_decoded {
        return Err(format!("uncompressed payload {name} exceeds the {max_decoded}-byte limit"));
    }
    let bytes = pack.payload_of(name).map_err(|error| format!("failed to decode packed payload {}:{name} within {max_decoded} bytes: {error}", pack.path))?;
    if file.is_compressed && bytes.len() > max_decoded {
        return Err(format!("failed to decode packed payload {}:{name} within {max_decoded} bytes: decoded size exceeds {max_decoded}", pack.path));
    }
    if let Some(expected) = expected.filter(|expected| *expected != bytes.len()) {
        return Err(format!("payload {name} has {} decoded bytes, expected {expected}", bytes.len()));
    }
    Ok(bytes)
}

fn is_template_path(path: &str) -> bool {
    let lowered = path.to_ascii_lowercase();
    let (Some(rest), true) = (lowered.strip_prefix("whmm_patch_templates/"), lowered.ends_with(".wh3patchtemplate.json")) else { return false };
    let middle_len = rest.len().saturating_sub(".wh3patchtemplate.json".len());
    if rest.len() < ".wh3patchtemplate.json".len() || middle_len == 0 {
        return false;
    }
    !path["whmm_patch_templates/".len().min(path.len())..].contains(['\n', '\r', '\u{2028}', '\u{2029}'])
}

/// `loadNativePatchFlowTemplate`.
fn load_template(ctx: &mut FlowContext, raw_config: Option<&Json>, text_value: &str) -> Res<Loaded> {
    let config = match get_node_config(raw_config, text_value) {
        Some(Json::Obj(object)) => object,
        _ => JsonObject::new(),
    };
    if trimmed_field(&config, "templatePath")?.filter(|path| !path.is_empty()).is_none() {
        return Err("Select a native patch template before running this node".into());
    }
    let template_pack_path = resolve_template_pack(ctx, &config)?;
    let pack = pack_index(ctx, &template_pack_path)?;
    let template_path = text_of_field(&config, "templatePath").replace('\\', "/");
    if !is_template_path(&template_path) {
        return Err("Native Patch templates must be under whmm_patch_templates/ and end in .wh3patchtemplate.json".into());
    }
    let key = pack_file_key(&template_path);
    let entries: Vec<&str> = pack.files.iter().filter(|file| pack_file_key(&file.name) == key).map(|file| file.name.as_str()).collect();
    if entries.len() != 1 {
        return Err(format!("Expected exactly one template entry '{}' in {}, found {}", text_of_field(&config, "templatePath"), pack.name, entries.len()));
    }
    let bytes = read_entry(&pack, entries[0], MAX_TEMPLATE_BYTES, None)?;
    let template = template::parse_template(&bytes)?;
    let mut config = config;
    config.insert("templatePath", Json::Str(template_path));
    Ok(Loaded { config, template_pack_path, pack, template })
}

fn text_of_field(config: &JsonObject, field: &str) -> String {
    config.get(field).map(Json::to_js_string).unwrap_or_default()
}

/// `readNativePatchFlowTableSchema`: the declared schema one table input offers.
pub fn read_schema_output(ctx: &mut FlowContext, input_id: &str, source_config: Option<&Json>, source_text: &str) -> Res<FlowData> {
    let loaded = load_template(ctx, source_config, source_text)?;
    let Some(input) = loaded.template.tables.iter().find(|input| input.id == input_id) else {
        return Err(format!("Native Patch template has no table input '{input_id}'"));
    };
    let parameter = loaded.template.parameter(&input.parameter).ok_or("Cannot read properties of undefined (reading 'type')")?;
    if parameter.get("type") != Some(&Json::Str("table".into())) {
        return Err(format!("Native Patch input '{input_id}' is not a table parameter"));
    }
    let mut columns = Vec::new();
    for column in parameter.get("columns").and_then(Json::as_arr).into_iter().flatten() {
        let name = column.get("name").cloned().unwrap_or(Json::Null);
        let kind = column.get("type").map(Json::to_js_string).unwrap_or_default();
        let mapped = match kind.as_str() {
            "ascii" => "StringU8",
            "bool" => "Boolean",
            "u32" => "I64",
            "i32" => "I32",
            "f32" => "F32",
            other => return Err(format!("Unsupported native patch table column type '{other}'")),
        };
        columns.push(obj([("name", name), ("type", Json::Str(mapped.into()))]));
    }
    Ok(FlowData::Json(obj([("type", Json::Str("CustomSchema".into())), ("schemaColumns", Json::Arr(columns))])))
}

/// `getNativePatchTableCellValue`.
fn cell_value(value: Option<&Json>, kind: &str, at: &str) -> Res<Json> {
    if kind == "ascii" {
        return match value {
            Some(Json::Str(text)) => Ok(Json::Str(text.clone())),
            _ => Err(format!("{at}: expected text")),
        };
    }
    if kind == "bool" {
        return match value {
            Some(Json::Bool(flag)) => Ok(Json::Bool(*flag)),
            Some(Json::Num(number)) if *number == 1.0 => Ok(Json::Bool(true)),
            Some(Json::Num(number)) if *number == 0.0 => Ok(Json::Bool(false)),
            Some(Json::Str(text)) if text == "1" || text == "true" => Ok(Json::Bool(true)),
            Some(Json::Str(text)) if text == "0" || text == "false" => Ok(Json::Bool(false)),
            _ => Err(format!("{at}: expected true/false or 1/0")),
        };
    }
    if let Some(Json::Num(number)) = value {
        return Ok(Json::Num(*number));
    }
    let Some(Json::Str(raw)) = value else { return Err(format!("{at}: expected a number")) };
    if crate::js_coerce::js_trim(raw).is_empty() {
        return Err(format!("{at}: expected a number"));
    }
    let text = crate::js_coerce::js_trim(raw);
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let matches = match kind {
        "u32" => digits(text),
        "i32" => digits(text.strip_prefix('-').unwrap_or(text)),
        _ => float_pattern(text),
    };
    if !matches {
        return Err(format!("{at}: expected a {kind} value"));
    }
    let number: f64 = text.parse().unwrap_or(f64::NAN);
    if !number.is_finite() {
        return Err(format!("{at}: expected a finite {kind} value"));
    }
    Ok(Json::Num(number))
}

/// `/^-?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/`.
fn float_pattern(text: &str) -> bool {
    let rest = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = match rest.find(['e', 'E']) {
        Some(at) => (&rest[..at], Some(&rest[at + 1..])),
        None => (rest, None),
    };
    if let Some(exponent) = exponent {
        let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return false;
        }
    }
    let all_digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    match mantissa.split_once('.') {
        Some((whole, fraction)) => (!whole.is_empty() && all_digits(whole) && all_digits(fraction)) || (whole.is_empty() && !fraction.is_empty() && all_digits(fraction)),
        None => !mantissa.is_empty() && all_digits(mantissa),
    }
}

fn posix_normalize(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if matches!(parts.last(), Some(last) if *last != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let body = parts.join("/");
    match (absolute, body.is_empty()) {
        (true, _) => format!("/{body}"),
        (false, true) => ".".into(),
        (false, false) => body,
    }
}

fn posix_dirname(path: &str) -> String {
    match path.trim_end_matches('/').rfind('/') {
        None => ".".into(),
        Some(0) => "/".into(),
        Some(at) => path[..at].to_string(),
    }
}

fn refusal(message: String) -> NodeResult<FlowData> {
    NodeResult { partial_save_refusal: true, ..NodeResult::failure(message) }
}

/// `executeNativePatchFlowNode`.
pub fn native_patch(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>) -> Res<NodeResult<FlowData>> {
    let loaded = load_template(ctx, call.config, call.text_value)?;
    let Loaded { config, template_pack_path, pack, template } = &loaded;
    let inputs: Vec<(String, Option<FlowData>)> = match call.input {
        InputData::NativePatchInputs(tables) => tables.clone(),
        _ => Vec::new(),
    };
    for (id, _) in &inputs {
        if !template.tables.iter().any(|declared| declared.id == *id) {
            return Err(format!("Native Patch template has no table input '{id}'"));
        }
    }

    let mut table_inputs: Vec<(String, Vec<Json>)> = Vec::new();
    let mut aggregate_rows = 0.0;
    let mut aggregate_bytes = 0usize;
    for declaration in &template.tables {
        let parameter = template.parameter(&declaration.parameter).ok_or("Cannot read properties of undefined (reading 'columns')")?;
        let columns: Vec<(String, String)> = parameter
            .get("columns")
            .and_then(Json::as_arr)
            .map(|items| items.iter().map(|column| (column.get("name").map(Json::to_js_string).unwrap_or_default(), column.get("type").map(Json::to_js_string).unwrap_or_default())).collect())
            .unwrap_or_default();
        let tables = match inputs.iter().find(|(id, _)| *id == declaration.id) {
            None | Some((_, None)) => Vec::new(),
            Some((_, Some(FlowData::Tables(selection)))) => selection.tables.clone(),
            Some(_) => return Err(format!("Native Patch input '{}' requires a TableSelection connection", declaration.id)),
        };
        let mut rows: Vec<Json> = Vec::new();
        for selected in &tables {
            let table = &selected.table;
            if table.table_schema.is_none() {
                return Err(format!("Native Patch input '{}' contains a table without a schema", declaration.id));
            }
            let mut indexes: Vec<usize> = Vec::new();
            for (name, _) in &columns {
                match table.column_index(name) {
                    Some(index) => indexes.push(index),
                    None => return Err(format!("Native Patch input '{}' is missing required column '{name}'", declaration.id)),
                }
            }
            let packed_rows = rows_of(call.scope, table);
            aggregate_rows += packed_rows.len() as f64;
            if rows.len() as f64 + packed_rows.len() as f64 > declaration.max_rows || aggregate_rows > template::MAX_INPUT_ROWS {
                return Err(format!("Native Patch input '{}' exceeds its bounded row count", declaration.id));
            }
            for (row_index, packed_row) in packed_rows.iter().enumerate() {
                let mut row = JsonObject::new();
                for ((name, kind), index) in columns.iter().zip(&indexes) {
                    let raw: Option<Json> = packed_row.get(*index).and_then(|cell| match cell {
                        RowCell::Synth(cell) => cell.0.get("resolvedKeyValue").filter(|value| !matches!(value, Json::Null)).cloned().or_else(|| cell.0.get("fields").and_then(Json::as_arr).and_then(|fields| fields.first()).and_then(|field| field.get("val")).cloned()),
                        typed => Some(Json::Str(table.resolved(typed))),
                    });
                    let value = cell_value(raw.as_ref(), kind, &format!("input '{}' row {row_index} column '{name}'", declaration.id))?;
                    aggregate_bytes += if let Json::Str(text) = &value { text.len() } else { 8 };
                    row.insert(name.clone(), value);
                    if aggregate_bytes > template::MAX_INPUT_BYTES {
                        return Err("Native Patch table inputs exceed the 64 MiB aggregate input bound".into());
                    }
                }
                rows.push(Json::Obj(row));
            }
        }
        table_inputs.push((declaration.id.clone(), rows));
    }

    // Terminal contributions skip Save Changes, so the refusal has to happen here, before anything is built.
    if let Err(refused) = call.scope.clear_whole_sink("Native Patch") {
        return Ok(refusal(refused.message));
    }
    let scalar_values = match config.get("scalarValues") {
        None | Some(Json::Null) => Json::Obj(JsonObject::new()),
        Some(value) => value.clone(),
    };
    let normalized = template::normalize_inputs(template, &scalar_values, &table_inputs)?;
    if !template.tables.is_empty() && normalized.tables.iter().all(|(_, rows)| rows.is_empty()) {
        return Ok(NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData { tables: Vec::new(), source_files: Vec::new() })))));
    }

    let template_path = text_of_field(config, "templatePath");
    let template_directory = posix_dirname(&template_path.replace('\\', "/"));
    let mut payloads: Vec<(String, Payload)> = Vec::new();
    let mut total_payload = 0usize;
    for block in template.native_patch.get("blocks").and_then(Json::as_arr).into_iter().flatten() {
        let Some(Json::Str(file)) = block.get("source").and_then(|source| source.get("file")) else { continue };
        let relative = file.replace('\\', "/");
        let entry_path = posix_normalize(&format!("{template_directory}/{relative}"));
        let key = pack_file_key(&entry_path);
        let matches: Vec<&str> = pack.files.iter().filter(|entry| pack_file_key(&entry.name) == key).map(|entry| entry.name.as_str()).collect();
        if matches.len() != 1 {
            return Err(format!("Expected exactly one payload '{entry_path}' in {}, found {}", pack.name, matches.len()));
        }
        let sha = block.get("source").and_then(|source| source.get("sha256")).map(Json::to_js_string).unwrap_or_default().to_lowercase();
        if let Some((_, previous)) = payloads.iter().find(|(lowered, _)| *lowered == relative.to_lowercase()) {
            if previous.sha256 != sha {
                return Err(format!("Template reuses payload '{relative}' with conflicting hashes"));
            }
            continue;
        }
        let size = block.get("size").and_then(|size| if let Json::Num(number) = size { Some(*number as usize) } else { None }).unwrap_or(0);
        let bytes = read_entry(pack, matches[0], size, Some(size))?;
        total_payload += bytes.len();
        if total_payload > template::MAX_INPUT_BYTES {
            return Err("Native Patch template payloads exceed the 64 MiB aggregate payload bound".into());
        }
        payloads.push((relative.to_lowercase(), Payload { path: relative, sha256: sha, bytes }));
    }

    let source_pack = ctx
        .flow_source_pack_name
        .clone()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| normalized_pack_name(&ctx.flow_source_pack_path.clone().filter(|path| !path.is_empty()).unwrap_or_else(|| template_pack_path.clone())));
    let flow_file = ctx.flow_file_name.clone().filter(|name| !name.is_empty()).unwrap_or_else(|| "manual-flow".to_string());
    let list: Vec<Payload> = payloads.into_iter().map(|(_, payload)| payload).collect();
    let contribution = template::create_contribution(template, &normalized, &source_pack, &flow_file, call.node_id, &list)?;
    let content = contribution.to_json_string().into_bytes();
    let identity = sha256_hex(format!("{source_pack}\0{flow_file}\0{}", call.node_id).as_bytes());
    let output_name = format!("whmm_patch_contributions/v1/{identity}.wh3patchcontrib.json");
    let entry = raw_entry(&output_name, &pack.name, template_pack_path, Arc::new(content), None);
    let source_files = vec![obj([("name", Json::Str(pack.name.clone())), ("path", Json::Str(template_pack_path.clone())), ("loaded", Json::Bool(true))])];
    let _ = basename;
    Ok(NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData { tables: vec![entry], source_files })))))
}
