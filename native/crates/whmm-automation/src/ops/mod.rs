//! The operations that have been ported.
mod app;
mod diff;
mod extract;
mod localization;
mod materials;
mod pack;
mod references;
pub mod rigid;
mod rigid_patch;
mod search;
mod subset;
pub(crate) mod table;
mod textures;
mod units;
mod users;
mod validate;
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

/// A map that keeps the order its keys were first added.
pub(crate) struct Ordered<T> {
    entries: Vec<(String, Option<T>)>,
    index: std::collections::HashMap<String, usize>,
}

impl<T> Ordered<T> {
    pub(crate) fn new() -> Self {
        Self {
            entries: Vec::new(),
            index: Default::default(),
        }
    }
    pub(crate) fn contains(&self, key: &str) -> bool {
        self.index.contains_key(key)
    }
    pub(crate) fn get(&self, key: &str) -> Option<&T> {
        self.entries.get(*self.index.get(key)?)?.1.as_ref()
    }
    pub(crate) fn entry(&mut self, key: &str, make: impl FnOnce() -> T) -> &mut T {
        let at = match self.index.get(key) {
            Some(&at) => at,
            None => {
                self.index.insert(key.to_string(), self.entries.len());
                self.entries.push((key.to_string(), None));
                self.entries.len() - 1
            }
        };
        self.entries[at].1.get_or_insert_with(make)
    }
    pub(crate) fn remove(&mut self, key: &str) {
        if let Some(at) = self.index.remove(key) {
            self.entries[at].1 = None;
        }
    }
    pub(crate) fn values(&self) -> impl Iterator<Item = &T> {
        self.iter().map(|(_, value)| value)
    }
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &T)> {
        self.entries
            .iter()
            .filter_map(|(key, value)| value.as_ref().map(|value| (key.as_str(), value)))
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.index.is_empty()
    }
}

impl<T> Ordered<T> {
    pub(crate) fn get_mut(&mut self, key: &str) -> Option<&mut T> {
        let at = *self.index.get(key)?;
        self.entries[at].1.as_mut()
    }
    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = (&str, &mut T)> {
        self.entries
            .iter_mut()
            .filter_map(|(key, value)| value.as_mut().map(|value| (key.as_str(), value)))
    }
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
        "pack_subset" => subset::subset,
        "pack_validate" => validate::validate,
        "pack_diff" => diff::diff,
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
        "app_status" => app::status,
        "mods_list" => app::mods_list,
        "presets_list" => app::presets_list,
        "presets_get" => app::presets_get,
        "mods_set" => app::mods_set,
        "game_launch" => app::game_launch,
        "game_stop" => app::game_stop,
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
    // Not from packs that changed while they were read.
    context.check_sources()?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::CancelToken;
    use crate::policy::FilesystemPolicy;

    #[test]
    fn nothing_is_published_from_a_source_that_changed() {
        let dir = std::env::temp_dir().join(format!("whmm-publish-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = |name: &str| dir.join(name).to_string_lossy().into_owned();
        let (source, output) = (text("source"), text("output"));
        std::fs::write(&source, b"one").unwrap();
        let context = Context::new(FilesystemPolicy::new(None, None, CancelToken::default()));
        let stat = whmm_platform::file_identity::stat(std::path::Path::new(&source)).unwrap();
        context.check_later(&source, &stat);
        std::fs::write(&source, b"other").unwrap();
        let error = publish(&context, &output, false, &[], b"result").unwrap_err();
        assert_eq!(error.code, crate::Code::Conflict);
        assert!(!std::path::Path::new(&output).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
