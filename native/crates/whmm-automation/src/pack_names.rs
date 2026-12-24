//! `packNames.ts`: a bare pack name ("my_mod.pack") becomes a path, looked up in the working directory, the game data
//! folder and the Steam workshop content folder.
use whmm_core::json::{Json, JsonObject};

use crate::context::Context;
use crate::discovery::{derive_workshop_content_folder, discover_game_folders};
use crate::error::{AutomationError, Code, Result};
use crate::object;
use crate::policy::join;
use crate::value::Value;

const SINGLE_FIELDS: [&str; 4] = ["packPath", "baselinePackPath", "beforePath", "afterPath"];
const MULTI_FIELDS: [&str; 3] = ["packPaths", "vanillaPackPaths", "sourcePackPaths"];

pub fn is_bare_pack_name(value: &str) -> bool {
    !value.contains(['\\', '/'])
        && !(value.len() >= 2
            && value.as_bytes()[0].is_ascii_alphabetic()
            && value.as_bytes()[1] == b':')
        && value.to_ascii_lowercase().ends_with(".pack")
        && value != ".pack"
}

#[derive(Default)]
struct Folders {
    data_path: Option<String>,
    content_folder: Option<String>,
    error: Option<String>,
}

fn folders(context: &Context, game_data_path: Option<&str>) -> Folders {
    let found = match game_data_path {
        Some(path) => context.policy.assert_read_path(path).map(|data| {
            let content = derive_workshop_content_folder(&data);
            (data, content)
        }),
        None => discover_game_folders(context).map(|found| {
            let content = found
                .content_folder
                .or_else(|| derive_workshop_content_folder(&found.data_path));
            (found.data_path, content)
        }),
    };
    match found {
        Ok((data, content)) => Folders {
            data_path: Some(data),
            content_folder: content,
            error: None,
        },
        Err(error) => Folders {
            error: Some(error.message),
            ..Folders::default()
        },
    }
}

fn is_readable_file(context: &Context, candidate: &str) -> bool {
    context
        .policy
        .assert_read_path(candidate)
        .ok()
        .and_then(|canonical| std::fs::metadata(canonical).ok())
        .is_some_and(|meta| meta.is_file())
}

/// The sub folders of the workshop content folder, sorted as Node's `readdir` returns them.
fn workshop_items(context: &Context, content_folder: &str) -> Vec<String> {
    let Ok(canonical) = context.policy.assert_read_path(content_folder) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(canonical) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(std::result::Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_unstable();
    names
        .iter()
        .map(|name| join(content_folder, name))
        .collect()
}

/// Replaces bare pack names in `request` and returns one diagnostic for each.
pub fn resolve_pack_inputs(context: &Context, request: &mut JsonObject) -> Result<Vec<Value>> {
    let mut names: Vec<String> = Vec::new();
    let mut add = |value: &Json| {
        if let Some(name) = value.as_str().filter(|name| is_bare_pack_name(name)) {
            if !names.iter().any(|n| n == name) {
                names.push(name.to_string());
            }
        }
    };
    SINGLE_FIELDS
        .iter()
        .filter_map(|field| request.get(field))
        .for_each(&mut add);
    MULTI_FIELDS
        .iter()
        .filter_map(|field| request.get(field).and_then(Json::as_arr))
        .flatten()
        .for_each(&mut add);
    if names.is_empty() {
        return Ok(Vec::new());
    }

    let game_data_path = request
        .get("gameDataPath")
        .and_then(Json::as_str)
        .map(str::to_string);
    let mut looked_up: Option<Folders> = None;
    let mut items: Option<Vec<String>> = None;
    let mut resolved: Vec<(String, String)> = Vec::new();
    for name in names {
        // A relative path to an existing file still means that file.
        if is_readable_file(context, &name) {
            continue;
        }
        context.cancel.check()?;
        let folders = looked_up.get_or_insert_with(|| folders(context, game_data_path.as_deref()));
        context.cancel.check()?;
        if let Some(data) = &folders.data_path {
            let candidate = join(data, &name);
            if is_readable_file(context, &candidate) {
                resolved.push((name, candidate));
                continue;
            }
        }
        let mut matches = Vec::new();
        if let Some(content) = &folders.content_folder {
            for item in items.get_or_insert_with(|| workshop_items(context, content)) {
                context.cancel.check()?;
                let candidate = join(item, &name);
                if is_readable_file(context, &candidate) {
                    matches.push(candidate);
                }
            }
        }
        if matches.len() > 1 {
            return Err(AutomationError::with(
                Code::Conflict,
                format!("Pack name {name} matches several workshop packs; pass a full path"),
                object!("candidates" => Value::strings(&matches)),
            ));
        }
        let Some(found) = matches.pop() else {
            let searched: Vec<&String> = [&folders.data_path, &folders.content_folder]
                .into_iter()
                .flatten()
                .collect();
            let mut details = object!("searched" => Value::strings(&searched));
            if let Some(error) = folders.error.as_ref().filter(|e| !e.is_empty()) {
                details.set("discoveryError", error);
            }
            return Err(AutomationError::with(
                Code::InvalidArgument,
                format!("Pack not found: {name} (looked in the working directory, game data and workshop folders)"),
                details,
            ));
        };
        resolved.push((name, found));
    }

    let replace = |value: &Json| {
        value
            .as_str()
            .and_then(|text| resolved.iter().find(|(name, _)| name == text))
            .map(|(_, path)| Json::Str(path.clone()))
    };
    for field in SINGLE_FIELDS {
        if let Some(new) = request.get(field).and_then(replace) {
            request.insert(field, new);
        }
    }
    for field in MULTI_FIELDS {
        if let Some(Json::Arr(items)) = request.get_mut(field) {
            for item in items {
                if let Some(new) = replace(item) {
                    *item = new;
                }
            }
        }
    }
    Ok(resolved
        .into_iter()
        .map(|(name, path)| {
            object!("code" => "PACK_NAME_RESOLVED", "severity" => "info", "message" => format!("Resolved {name} to {path}"))
        })
        .collect())
}
