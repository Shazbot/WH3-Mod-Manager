//! Bulk rename of packed files, with a backup.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use whmm_core::pack_write::normalize_pack_file_path_key;

use crate::backend::CommandContext;
use crate::error::CommandError;
use super::game_of;
use super::registry::stamp_of;
use super::save::writer_error;

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackBulkRenameArgs {
    pub path: String,
    pub search_pattern: String,
    pub replace_target: String,
    pub use_regex: bool,
    #[serde(default)]
    pub is_dev: bool,
    #[serde(default)]
    pub path_filter: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackBulkRenameResult {
    pub renamed_count: u32,
    pub backup_path: Option<String>,
}

/// Immediate bulk filename rename, matching `renamePackedFilesWithOptions`: a timestamped backup is made before
/// atomically replacing the pack. Staged edits are deliberately left untouched with their old source stamp.
pub async fn pack_bulk_rename(
    ctx: CommandContext,
    args: PackBulkRenameArgs,
) -> Result<PackBulkRenameResult, CommandError> {
    let game = game_of(&ctx.backend().app().current_game_name())?;
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_heavy(move || {
            if args.path.starts_with("memory://") {
                return Err(CommandError::invalid_args(
                    "Bulk rename requires a disk pack",
                ));
            }
            let path_filter = args
                .path_filter
                .as_deref()
                .unwrap_or_default()
                .trim()
                .to_owned();
            let regex_source = if args.use_regex {
                args.search_pattern.clone()
            } else {
                let mut escaped = String::new();
                for ch in args.search_pattern.chars() {
                    if ".*+?^${}()|[]\\".contains(ch) {
                        escaped.push('\\');
                    }
                    escaped.push(ch);
                }
                escaped
            };
            let regex = regress::Regex::new(&regex_source).map_err(|error| {
                CommandError::invalid_args(format!("Invalid rename pattern: {error}"))
            })?;
            let _saving = backend
                .shared
                .packs
                .save_gate
                .lock()
                .map_err(|_| CommandError::internal("pack save gate poisoned"))?;
            let slot = backend.shared.packs.slot(&args.path)?;
            let operation = slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?
                .operation
                .clone();
            let _operation = operation
                .lock()
                .map_err(|_| CommandError::internal("pack operation poisoned"))?;
            let source = backend.shared.packs.open_slot(&args.path, game, &slot)?;
            let expected = source.stamp;
            let source_path = args.path.clone();
            let mut additions = Vec::new();
            let mut removed = Vec::new();
            let mut destinations = HashSet::new();
            let mut renamed_count = 0u32;
            for (index, entry) in source.sorted() {
                if !path_filter.is_empty() {
                    let folder = entry
                        .name
                        .rsplit_once('\\')
                        .map(|(folder, _)| folder)
                        .unwrap_or_default();
                    if !folder.contains(&path_filter) {
                        continue;
                    }
                }
                let basename = entry.name.rsplit('\\').next().unwrap_or(&entry.name);
                let replaced = js_regex_replace(basename, &regex, &args.replace_target);
                if replaced == basename {
                    continue;
                }
                if entry.file_name_hash.is_some() {
                    return Err(CommandError::invalid_args(format!(
                        "Cannot rename '{}' because its pack index stores a filename hash that cannot be recalculated safely",
                        entry.name
                    )));
                }
                let new_name = entry.name.rsplit_once('\\').map_or_else(
                    || replaced.clone(),
                    |(folder, _)| format!("{folder}\\{replaced}"),
                );
                if new_name.is_empty()
                    || new_name.contains('\0')
                    || new_name.split('\\').any(|part| part == "..")
                {
                    return Err(CommandError::invalid_args(format!(
                        "Invalid rename path: {new_name}"
                    )));
                }
                let key = normalize_pack_file_path_key(&new_name);
                if !destinations.insert(key) {
                    return Err(CommandError::invalid_args(format!(
                        "Multiple files would be renamed to {new_name}"
                    )));
                }
                let mut renamed = whmm_core::pack_write::PackWriteEntry::from_index_entry(
                    source.reader().index(),
                    index,
                );
                renamed.name = new_name;
                additions.push(renamed);
                removed.push(entry.name.clone());
                renamed_count += 1;
            }
            if renamed_count == 0 && !args.is_dev {
                return Ok(PackBulkRenameResult {
                    renamed_count: 0,
                    backup_path: None,
                });
            }
            let existing_keys: HashSet<_> = source
                .entries()
                .iter()
                .map(|entry| normalize_pack_file_path_key(&entry.name))
                .collect();
            for entry in &additions {
                let key = normalize_pack_file_path_key(&entry.name);
                if existing_keys.contains(&key)
                    && !removed
                        .iter()
                        .any(|name| normalize_pack_file_path_key(name) == key)
                {
                    return Err(CommandError::invalid_args(format!(
                        "Rename destination already exists: {}",
                        entry.name
                    )));
                }
            }
            let backup_path = create_pack_backup(&args.path)?;
            let options = whmm_core::pack_write::RewriteOptions {
                replace_duplicates: true,
                removed_file_names: removed,
                ..Default::default()
            };
            let write_result = whmm_core::pack_write::write_pack_gui_as(
                &args.path,
                game,
                additions,
                Some(source.reader()),
                &options,
                true,
                move || {
                    if stamp_of(&source_path).ok() != Some(expected) {
                        return Err(whmm_core::pack_write::PackSaveError::SourceChanged);
                    }
                    Ok(())
                },
            );
            if let Err(error) = write_result {
                let _ = std::fs::remove_file(&backup_path);
                return Err(writer_error(error));
            }
            backend.app().note_programmatic_pack_write(&args.path);
            // Do not clear the overlay or refresh its source stamp. A later staged save must detect the external rewrite.
            backend.shared.packs.invalidate(&args.path);
            Ok(PackBulkRenameResult {
                renamed_count,
                backup_path: Some(backup_path),
            })
        })
        .await?
}

fn create_pack_backup(path: &str) -> Result<String, CommandError> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    for offset in 0..1000u128 {
        let candidate = format!("{path}.backup.{}", now.saturating_add(offset));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut output) => {
                let result = (|| {
                    let mut input = std::fs::File::open(path)?;
                    std::io::copy(&mut input, &mut output)?;
                    output.sync_all()
                })();
                if let Err(error) = result {
                    let _ = std::fs::remove_file(&candidate);
                    return Err(CommandError::internal(format!(
                        "Could not create pack backup: {error}"
                    )));
                }
                return Ok(candidate);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(CommandError::internal(format!(
                    "Could not create pack backup path: {error}"
                )))
            }
        }
    }
    Err(CommandError::internal(
        "Could not allocate a unique pack backup path",
    ))
}

pub(super) fn js_regex_replace(input: &str, regex: &regress::Regex, replacement: &str) -> String {
    let mut output = String::new();
    let mut cursor = 0usize;
    for matched in regex.find_iter(input) {
        let start = matched.range.start;
        let end = matched.range.end;
        if start < cursor {
            continue;
        }
        output.push_str(&input[cursor..start]);
        let mut chars = replacement.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch != '$' {
                output.push(ch);
                continue;
            }
            match chars.peek().copied() {
                Some('$') => {
                    chars.next();
                    output.push('$');
                }
                Some('&') => {
                    chars.next();
                    output.push_str(&input[start..end]);
                }
                Some('`') => {
                    chars.next();
                    output.push_str(&input[..start]);
                }
                Some('\'') => {
                    chars.next();
                    output.push_str(&input[end..]);
                }
                Some('<') => {
                    chars.next();
                    let name: String = chars.by_ref().take_while(|ch| *ch != '>').collect();
                    if matched.named_groups().next().is_some() {
                        if let Some(range) = matched.named_group(&name) {
                            output.push_str(&input[range]);
                        }
                    } else {
                        output.push_str("$<");
                        output.push_str(&name);
                        output.push('>');
                    }
                }
                Some(digit @ '1'..='9') => {
                    chars.next();
                    let mut group = digit.to_digit(10).unwrap_or(0) as usize;
                    if let Some(next @ '0'..='9') = chars.peek().copied() {
                        let candidate = group * 10 + next.to_digit(10).unwrap_or(0) as usize;
                        if candidate <= matched.captures.len() {
                            chars.next();
                            group = candidate;
                        }
                    }
                    if group <= matched.captures.len() {
                        if let Some(range) = matched.group(group) {
                            output.push_str(&input[range]);
                        }
                    } else {
                        output.push('$');
                        output.push(digit);
                    }
                }
                _ => output.push('$'),
            }
        }
        cursor = end;
    }
    output.push_str(&input[cursor..]);
    output
}
