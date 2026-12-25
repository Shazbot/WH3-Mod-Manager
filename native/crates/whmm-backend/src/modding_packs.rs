//! Modding-folder packs (S24-1a): `createModdingFolderPacks` of `src/moddingFolderPacks.ts`. Every folder under
//! `<data>/modding` becomes one pack in `<game>/whmm_modding` (an enabled mod of the same name is appended to, its
//! duplicates replaced), `.tsv` files carrying an RPFM metadata line are converted to DB/Loc tables on the way.
//!
//! Differences from the TypeScript (user decisions): packs are published atomically through the shared pack writer
//! (D-WRITE-ATOMIC, a temp file renamed over the target); folders and files sort with `whmm_core::collation`, so the
//! append order of non-ASCII names can differ (D-APPEND-ORDER / D-COLLATION); conversion errors follow `rpfm_tsv`
//! (D-TSV-*).

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(any(test, feature = "test-harness"))]
use serde::{Deserialize, Serialize};
use whmm_core::collation;
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_core::pack_write::{write_pack_append_fast, write_pack_sorted, PackType, PackWriteEntry, RewriteOptions};
use whmm_flows::js_coerce::js_trim;

#[cfg(any(test, feature = "test-harness"))]
use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
#[cfg(any(test, feature = "test-harness"))]
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::game_paths::path_from_units;
use crate::node_fs_error::node_fs_error_message;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::rpfm_tsv::{convert_rpfm_tsv, TsvSchema};
#[cfg(any(test, feature = "test-harness"))]
use crate::rpfm_tsv::shared_schema;

const BACKUPS_FOLDER: &str = "whmm_backups";

/// An enabled mod a modding folder may extend: matched by exact pack name.
#[derive(Debug, Clone)]
pub struct EnabledMod {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModdingFolderPack {
    pub folder_path: PathBuf,
    pub pack_name: String,
    pub pack_path: PathBuf,
    /// Index into the enabled mods of the one that was appended to.
    pub source_mod_index: Option<usize>,
}

/// `getModdingPackName`.
pub fn get_modding_pack_name(folder_name: &str) -> String {
    if folder_name.to_lowercase().ends_with(".pack") {
        folder_name.to_owned()
    } else {
        format!("{folder_name}.pack")
    }
}

fn split_lines(contents: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = contents.split('\n').collect();
    let last = lines.len() - 1;
    for line in &mut lines[..last] {
        *line = line.strip_suffix('\r').unwrap_or(line);
    }
    lines
}

fn fs_message(error: &io::Error, syscall: &str, path: &Path) -> String {
    node_fs_error_message(error, syscall, path)
}

/// Sorted `(name, isDirectory, isFile)` of a folder; links are neither.
fn read_entries(folder: &Path) -> Result<Vec<(String, bool, bool)>, String> {
    let list = |folder: &Path| -> io::Result<Vec<(String, bool, bool)>> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            entries.push((entry.file_name().to_string_lossy().into_owned(), kind.is_dir(), kind.is_file()));
        }
        Ok(entries)
    };
    let mut entries = list(folder).map_err(|error| fs_message(&error, "scandir", folder))?;
    entries.sort_by(|a, b| collation::compare(&a.0, &b.0));
    Ok(entries)
}

type SchemaLoader<'a> = dyn FnMut() -> Result<Arc<TsvSchema>, String> + 'a;

fn collect_folder_files(
    folder: &Path,
    prefix: &str,
    schema: &mut SchemaLoader,
    files: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), String> {
    for (name, is_dir, is_file) in read_entries(folder)? {
        let path = folder.join(&name);
        let packed_name = if prefix.is_empty() { name.clone() } else { format!("{prefix}\\{name}") };
        if is_dir {
            if name != BACKUPS_FOLDER {
                collect_folder_files(&path, &packed_name, schema, files)?;
            }
            continue;
        }
        if !is_file {
            continue;
        }
        let bytes = fs::read(&path).map_err(|error| fs_message(&error, "open", &path))?;
        if name.to_lowercase().ends_with(".tsv") {
            let contents = String::from_utf8_lossy(&bytes).into_owned();
            if split_lines(&contents).get(1).is_some_and(|line| js_trim(line).starts_with('#')) {
                let schemas = schema()?;
                if let Some(converted) = convert_rpfm_tsv(&contents, &packed_name, &schemas, &path.to_string_lossy())? {
                    files.push((converted.name, converted.bytes));
                    continue;
                }
            }
        }
        files.push((packed_name, bytes));
    }
    Ok(())
}

fn modding_folders(modding_path: &Path) -> Result<Vec<PathBuf>, String> {
    match read_entries(modding_path) {
        Ok(entries) => Ok(entries
            .into_iter()
            .filter(|(name, is_dir, _)| *is_dir && name != BACKUPS_FOLDER)
            .map(|(name, _, _)| modding_path.join(name))
            .collect()),
        Err(message) if message.starts_with("ENOENT:") => Ok(Vec::new()),
        Err(message) => Err(message),
    }
}

/// Builds one pack per modding folder in `output_path`. Errors are the messages the TypeScript threw; packs
/// written before an error stay on disk.
pub fn create_modding_folder_packs(
    modding_path: &Path,
    output_path: &Path,
    game: PackGame,
    enabled_mods: &[EnabledMod],
    schema: &mut SchemaLoader,
) -> Result<Vec<ModdingFolderPack>, String> {
    let folders = modding_folders(modding_path)?;
    if folders.is_empty() {
        return Ok(Vec::new());
    }
    fs::create_dir_all(output_path).map_err(|error| fs_message(&error, "mkdir", output_path))?;

    let mut results = Vec::new();
    let mut output_names = HashSet::new();
    // The schema is loaded once, on the first TSV that needs it.
    let mut loaded: Option<Arc<TsvSchema>> = None;
    let mut load_once = || -> Result<Arc<TsvSchema>, String> {
        if loaded.is_none() {
            loaded = Some(schema()?);
        }
        Ok(loaded.clone().expect("just loaded"))
    };

    for folder in folders {
        let folder_name = folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let pack_name = get_modding_pack_name(&folder_name);
        if !output_names.insert(pack_name.to_lowercase()) {
            return Err(format!("Multiple modding folders would create the same pack: {pack_name}"));
        }

        let mut files = Vec::new();
        collect_folder_files(&folder, "", &mut load_once, &mut files)?;
        if files.is_empty() {
            continue;
        }
        let mut packed_names = HashSet::new();
        for (name, _) in &files {
            if !packed_names.insert(name.to_lowercase()) {
                return Err(format!("Multiple files in modding folder would create the same packed file: {name}"));
            }
        }

        let source_mod_index = enabled_mods.iter().position(|candidate| candidate.name == pack_name);
        let existing = match source_mod_index {
            Some(index) => Some(
                PackReader::open(&enabled_mods[index].path, game, DEFAULT_MAX_INDEX_BYTES).map_err(|error| error.0)?,
            ),
            None => None,
        };
        let pack_path = output_path.join(&pack_name);
        let additions: Vec<PackWriteEntry> =
            files.into_iter().map(|(name, bytes)| PackWriteEntry::buffer(name, bytes, false)).collect();
        let target = pack_path.to_string_lossy().into_owned();
        match &existing {
            Some(reader) => write_pack_append_fast(
                &target,
                reader.index(),
                additions,
                &RewriteOptions { replace_duplicates: true, ..RewriteOptions::default() },
            ),
            None => write_pack_sorted(&target, game, additions, &[], PackType::Mod),
        }
        .map_err(|error| error.0)?;
        results.push(ModdingFolderPack { folder_path: folder, pack_name, pack_path, source_mod_index });
    }
    Ok(results)
}

// ---------------------------------------------------------------------------------------------------------------
// Command

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModdingEnabledMod {
    pub name: String,
    pub path_units: Vec<u16>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModdingFolderPacksArgs {
    pub modding_path_units: Vec<u16>,
    pub output_path_units: Vec<u16>,
    /// The pack game id (`wh3`, `wh2`, ...), also the game of the packs written.
    pub game: String,
    pub enabled_mods: Vec<ModdingEnabledMod>,
    /// `schema_<game>.json.zst`, needed only when a folder holds an RPFM TSV.
    #[serde(default)]
    #[specta(optional)]
    pub schema_path: Option<String>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModdingFolderPackView {
    pub folder_path: String,
    pub pack_name: String,
    pub pack_path: String,
    /// Index into `enabledMods` of the mod that was appended to.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub source_mod_index: Option<u32>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModdingFolderPacksResult {
    pub packs: Vec<ModdingFolderPackView>,
}

#[cfg(any(test, feature = "test-harness"))]
/// `createModdingFolderPacks`: failures are `MODDING_PACKS` errors carrying the TypeScript message.
#[specta::specta]
pub async fn modding_folder_packs_create(
    ctx: CommandContext,
    args: ModdingFolderPacksArgs,
) -> Result<ModdingFolderPacksResult, CommandError> {
    let invalid_path = || CommandError::new("INVALID_PATH", "The path is not valid on this platform");
    let modding_path = path_from_units(&args.modding_path_units).ok_or_else(invalid_path)?;
    let output_path = path_from_units(&args.output_path_units).ok_or_else(invalid_path)?;
    let game = PackGame::from_id(&args.game).ok_or_else(|| CommandError::invalid_args(format!("Unknown game {}", args.game)))?;
    let mut enabled = Vec::new();
    for entry in &args.enabled_mods {
        let path = path_from_units(&entry.path_units).ok_or_else(invalid_path)?;
        enabled.push(EnabledMod { name: entry.name.clone(), path: path.to_string_lossy().into_owned() });
    }
    let schema_path = args.schema_path;
    ctx.backend()
        .spawn_heavy(move || {
            let mut schema = || match &schema_path {
                Some(path) => shared_schema(path),
                None => Err("No schema is available for RPFM TSV conversion".to_owned()),
            };
            create_modding_folder_packs(&modding_path, &output_path, game, &enabled, &mut schema)
                .map(|packs| ModdingFolderPacksResult {
                    packs: packs
                        .into_iter()
                        .map(|pack| ModdingFolderPackView {
                            folder_path: pack.folder_path.to_string_lossy().into_owned(),
                            pack_name: pack.pack_name,
                            pack_path: pack.pack_path.to_string_lossy().into_owned(),
                            source_mod_index: pack.source_mod_index.map(|index| index as u32),
                        })
                        .collect(),
                })
                .map_err(|message| CommandError::new("MODDING_PACKS", message))
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![modding_folder_packs_create]
}

#[cfg(test)]
#[path = "modding_packs_tests.rs"]
mod tests;
