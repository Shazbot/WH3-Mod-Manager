//! Pack import planning (S24-1a): `planPackImport` of `src/utility/packImportPlan.ts`. Walks the dropped files and
//! folders, maps each file to its destination pack path (an RPFM TSV's metadata line can rename it) and reports
//! conflicts with the open pack and unsaved edits. The caller supplies the existing names; this reads only the disk.
//!
//! Differences from the TypeScript (user decisions): folder entries sort with `whmm_core::collation` (D-COLLATION);
//! the metadata version must be decimal digits (D-TSV-VERSION), so a TSV with an empty version keeps its disk-derived
//! name. Ported as-is: the leading `.\` of a target folder stays in the pack path, and a duplicate destination is
//! reported before empty-folder handling.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};
use whmm_core::collation;
use whmm_core::pack_write::normalize_pack_file_path_key;
use whmm_flows::js_coerce::js_trim;

use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
use crate::node_fs_error::node_fs_error_message;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::rpfm_tsv::get_rpfm_tsv_metadata;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum PackImportSourceKind {
    File,
    Folder,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackImportSource {
    pub path: String,
    pub kind: PackImportSourceKind,
}

/// The two places a destination can already be taken, kept apart so the modal can say which.
#[derive(Debug, Clone, Default, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ExistingPackFilePaths {
    pub pack: Vec<String>,
    pub unsaved: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum PackImportConflict {
    Pack,
    Unsaved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackImportItem {
    pub disk_path: String,
    pub pack_file_path: String,
    pub is_rpfm_tsv: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub conflicts_with: Option<PackImportConflict>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackImportPlanError {
    pub disk_path: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackImportPlan {
    pub items: Vec<PackImportItem>,
    pub errors: Vec<PackImportPlanError>,
}

fn is_separator(character: char) -> bool {
    character == '/' || character == '\\'
}

/// `normalizePackFilePath`.
fn normalize_pack_file_path(value: &str) -> String {
    let mut collapsed = String::with_capacity(value.len());
    let mut last_separator = false;
    for character in value.chars() {
        let character = if character == '/' { '\\' } else { character };
        if character == '\\' {
            if !last_separator {
                collapsed.push(character);
            }
            last_separator = true;
        } else {
            collapsed.push(character);
            last_separator = false;
        }
    }
    js_trim(collapsed.trim_start_matches('\\')).to_owned()
}

fn has_parent_segment(value: &str) -> bool {
    normalize_pack_file_path(value).split('\\').any(|segment| segment == "..")
}

fn join_pack_file_path(first: &str, second: &str) -> String {
    if first.is_empty() {
        return second.to_owned();
    }
    if second.is_empty() {
        return first.to_owned();
    }
    format!("{}\\{}", first.trim_end_matches(is_separator), second.trim_start_matches(is_separator))
}

/// `nodePath.basename` after turning both separators into the platform one: the last non-empty segment.
fn disk_basename(value: &str) -> &str {
    value.trim_end_matches(is_separator).rsplit(is_separator).next().unwrap_or("")
}

/// `nodePath.join(folder, name)` for an already-clean folder path and a plain entry name.
fn join_disk_path(folder: &str, name: &str) -> String {
    let trimmed = folder.trim_end_matches(is_separator);
    if folder.is_empty() {
        name.to_owned()
    } else if trimmed.is_empty() {
        format!("{folder}{name}")
    } else {
        format!("{trimmed}{}{name}", std::path::MAIN_SEPARATOR)
    }
}

/// `contents.split(/\r?\n/)`.
fn split_lines(contents: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = contents.split('\n').collect();
    let last = lines.len() - 1;
    for line in &mut lines[..last] {
        *line = line.strip_suffix('\r').unwrap_or(line);
    }
    lines
}

/// The start of a file, in 4096-byte reads, until it holds two newlines (or ends), decoded leniently.
fn read_file_head(path: &str) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    while bytes.iter().filter(|byte| **byte == b'\n').count() < 2 {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn is_rpfm_tsv_path(path: &str) -> bool {
    path.to_lowercase().ends_with(".tsv")
}

/// `(isRpfmTsv, packFilePath)`: a `.tsv` whose second line starts with `#` is RPFM's, and its metadata may rename it.
fn resolve_tsv_destination(disk_path: &str, pack_file_path: &str) -> (bool, String) {
    if !is_rpfm_tsv_path(disk_path) {
        return (false, pack_file_path.to_owned());
    }
    // An unreadable file stays a normal disk file so the apply phase reports the error per file.
    let Ok(head) = read_file_head(disk_path) else { return (false, pack_file_path.to_owned()) };
    let lines = split_lines(&head);
    let Some(second_line) = lines.get(1).filter(|line| js_trim(line).starts_with('#')) else {
        return (false, pack_file_path.to_owned());
    };
    // A bad metadata line keeps the marker; the converter reports the validation error at apply time.
    let packed = match get_rpfm_tsv_metadata(second_line, pack_file_path) {
        Ok(Some(metadata)) => metadata.packed_file_name,
        _ => pack_file_path.to_owned(),
    };
    (true, packed)
}

struct Discovered {
    disk_path: String,
    relative_path: String,
}

fn walk_folder(folder: &str, relative: &str, found: &mut Vec<Discovered>, errors: &mut Vec<PackImportPlanError>) {
    let mut entries = match read_folder(folder) {
        Ok(entries) => entries,
        Err(error) => {
            errors.push(PackImportPlanError {
                disk_path: folder.to_owned(),
                message: node_fs_error_message(&error, "scandir", Path::new(folder)),
            });
            return;
        }
    };
    entries.sort_by(|a, b| collation::compare(&a.0, &b.0));
    for (name, is_folder) in entries {
        let disk_path = join_disk_path(folder, &name);
        let next_relative = if relative.is_empty() { name } else { format!("{relative}\\{name}") };
        if is_folder {
            walk_folder(&disk_path, &next_relative, found, errors);
        } else {
            found.push(Discovered { disk_path, relative_path: next_relative });
        }
    }
}

/// `(name, isFolder)`: only real directories are folders; links and everything else are files.
fn read_folder(folder: &str) -> std::io::Result<Vec<(String, bool)>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        entries.push((entry.file_name().to_string_lossy().into_owned(), entry.file_type()?.is_dir()));
    }
    Ok(entries)
}

pub fn plan_pack_import(sources: &[PackImportSource], target_folder: &str, existing: &ExistingPackFilePaths) -> PackImportPlan {
    let mut errors = Vec::new();
    let mut discovered = Vec::new();
    for source in sources {
        match source.kind {
            PackImportSourceKind::Folder => walk_folder(&source.path, "", &mut discovered, &mut errors),
            PackImportSourceKind::File => discovered.push(Discovered {
                disk_path: source.path.clone(),
                relative_path: disk_basename(&source.path).to_owned(),
            }),
        }
    }

    let normalized_target = normalize_pack_file_path(target_folder);
    let mut candidates: Vec<(String, String, bool)> = Vec::new();
    for file in discovered {
        let initial = normalize_pack_file_path(&join_pack_file_path(&normalized_target, &file.relative_path));
        if initial.is_empty() || has_parent_segment(&initial) {
            let shown = if initial.is_empty() { file.relative_path.clone() } else { initial };
            errors.push(PackImportPlanError {
                disk_path: file.disk_path,
                message: format!("Rejected path outside the pack: {shown}"),
            });
            continue;
        }
        let (is_rpfm_tsv, pack_file_path) = resolve_tsv_destination(&file.disk_path, &initial);
        if has_parent_segment(&pack_file_path) {
            errors.push(PackImportPlanError {
                disk_path: file.disk_path,
                message: format!("Rejected path outside the pack: {pack_file_path}"),
            });
            continue;
        }
        candidates.push((file.disk_path, pack_file_path, is_rpfm_tsv));
    }

    let pack_keys: HashSet<String> = existing.pack.iter().map(|path| normalize_pack_file_path_key(path)).collect();
    let unsaved_keys: HashSet<String> = existing.unsaved.iter().map(|path| normalize_pack_file_path_key(path)).collect();
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for (disk_path, pack_file_path, is_rpfm_tsv) in candidates {
        let key = normalize_pack_file_path_key(&pack_file_path);
        if !seen.insert(key.clone()) {
            errors.push(PackImportPlanError { disk_path, message: format!("Multiple disk files map to {pack_file_path}") });
            continue;
        }
        let conflicts_with = if unsaved_keys.contains(&key) {
            Some(PackImportConflict::Unsaved)
        } else if pack_keys.contains(&key) {
            Some(PackImportConflict::Pack)
        } else {
            None
        };
        items.push(PackImportItem { disk_path, pack_file_path, is_rpfm_tsv, conflicts_with });
    }
    PackImportPlan { items, errors }
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackImportPlanArgs {
    pub sources: Vec<PackImportSource>,
    pub target_folder: String,
    pub existing_pack_file_paths: ExistingPackFilePaths,
}

/// `planPackImport`. Read errors of a folder are plan errors, not command errors.
#[specta::specta]
pub async fn pack_import_plan(ctx: CommandContext, args: PackImportPlanArgs) -> Result<PackImportPlan, CommandError> {
    ctx.backend()
        .spawn_cpu(move || plan_pack_import(&args.sources, &args.target_folder, &args.existing_pack_file_paths))
        .await
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![pack_import_plan]
}

#[cfg(test)]
#[path = "pack_import_plan_tests.rs"]
mod tests;
