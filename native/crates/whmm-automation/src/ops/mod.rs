//! The operations that have been ported.
mod extract;
mod localization;
mod materials;
mod pack;
mod references;
pub mod rigid;
mod rigid_patch;
mod search;
pub(crate) mod table;
mod textures;
mod units;
mod users;
mod write;

use whmm_core::json::{Json, JsonObject};

use crate::context::Context;
use crate::error::Result;
use crate::policy::{AtomicOutput, Step};
use crate::value::Value;

pub struct Outcome {
    pub data: Value,
    pub diagnostics: Vec<Value>,
}

pub type Handler = fn(&Context, &JsonObject) -> Result<Outcome>;

/// The handler of an operation; `None` is one that is not ported yet.
pub fn handler(operation: &str) -> Option<Handler> {
    Some(match operation {
        "pack_info" => pack::info,
        "pack_list_files" => pack::list_files,
        "pack_read_file" => pack::read_file,
        "pack_search" => search::search,
        "pack_read_table" => table::read_table,
        "pack_query_table" => table::query_table,
        "pack_patch_table" => table::patch_table,
        "pack_create" => write::create,
        "pack_write_files" => write::write_files,
        "pack_clone" => write::clone,
        "pack_extract" => extract::extract,
        "pack_textures" => textures::textures,
        "pack_texture_inspect" => textures::inspect,
        "rigid_inspect" => rigid::inspect,
        "rigid_patch" => rigid_patch::patch,
        "asset_resolve_references" => references::resolve,
        "asset_find_references" => references::find,
        "asset_users" => users::users,
        "asset_materials" => materials::materials,
        "localization_lookup" => localization::lookup,
        "unit_resolve" => units::resolve,
        _ => return None,
    })
}

fn strings<'a>(request: &'a JsonObject, key: &str) -> Vec<&'a str> {
    match request.get(key) {
        Some(Json::Arr(items)) => items.iter().filter_map(Json::as_str).collect(),
        _ => Vec::new(),
    }
}

// A validated request has every field its schema requires or defaults, with the right type.
fn text<'a>(request: &'a JsonObject, key: &str) -> &'a str {
    optional_text(request, key).unwrap_or_default()
}

fn optional_text<'a>(request: &'a JsonObject, key: &str) -> Option<&'a str> {
    request.get(key).and_then(Json::as_str)
}

fn flag(request: &JsonObject, key: &str) -> bool {
    matches!(request.get(key), Some(Json::Bool(true)))
}

fn count(request: &JsonObject, key: &str) -> usize {
    match request.get(key) {
        Some(Json::Num(number)) => *number as usize,
        _ => 0,
    }
}

/// `page()`: `total, offset, limit, items, nextOffset, hasMore` added to `into`.
fn page(into: &mut Value, mut values: Vec<Value>, offset: usize, limit: usize) {
    let total = values.len();
    let end = offset.saturating_add(limit);
    let items: Vec<Value> = values.drain(offset.min(total)..end.min(total)).collect();
    into.set("total", total);
    into.set("offset", offset);
    into.set("limit", limit);
    into.set("items", items);
    into.set(
        "nextOffset",
        if end < total {
            Value::from(end)
        } else {
            Value::Null
        },
    );
    into.set("hasMore", end < total);
}

/// Writes `bytes` to `output` atomically and returns the path written.
fn publish(
    context: &Context,
    output: &str,
    overwrite: bool,
    sources: &[String],
    bytes: &[u8],
) -> Result<String> {
    let produce: Step<'_> = Box::new(|path| {
        std::fs::write(path, bytes)
            .map_err(|e| crate::error::fs_error(&e, "open", &path.to_string_lossy()))
    });
    context.policy.with_atomic_output(
        AtomicOutput {
            output_path: output,
            overwrite,
            source_paths: sources,
        },
        produce,
        None,
    )
}

/// `withReport`: the full result as a new file, when the request asks for one.
fn report(
    context: &Context,
    request: &JsonObject,
    sources: &[String],
    full: &Value,
) -> Result<Option<String>> {
    let Some(path) = optional_text(request, "reportPath") else {
        return Ok(None);
    };
    let body = format!("{}\n", full.to_json_pretty());
    publish(context, path, false, sources, body.as_bytes()).map(Some)
}
