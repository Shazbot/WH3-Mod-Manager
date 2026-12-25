use crate::backend::CommandContext;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::{collect_commands, registry::Command};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SelectionMod {
    pub name: String,
    #[serde(default)]
    pub human_name: Option<String>,
    pub path: String,
    pub mod_directory: String,
    pub source_kind: String,
    #[serde(default)]
    pub is_in_modding: bool,
    #[serde(default)]
    pub is_in_data: bool,
    pub workshop_id: Option<String>,
    pub req_mod_id_to_name: Option<Vec<(String, String)>>,
    pub dependency_packs: Option<Vec<String>>,
}
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SelectionArgs {
    pub mods: Vec<SelectionMod>,
    pub data_pack_names: Vec<String>,
}
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SelectionResult {
    pub mods: Vec<SelectionMod>,
    pub staged_directories: Vec<String>,
    pub folder_reasons: Vec<(String, String)>,
}

fn comparable(dir: &str) -> String {
    crate::file_identity::node_resolve(dir).to_lowercase()
}
fn pack_names(dir: &str) -> Vec<String> {
    std::fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().to_lowercase();
            n.ends_with(".pack").then_some(n)
        })
        .collect()
}
fn has_visuals(path: &str) -> bool {
    crate::workshop_optimizer::inspect::pack_has_optimizable_visuals(Path::new(path))
}

pub fn select(args: SelectionArgs) -> Result<SelectionResult, CommandError> {
    let data: HashSet<_> = args
        .data_pack_names
        .iter()
        .map(|n| n.to_lowercase())
        .collect();
    let eligible: Vec<_> = args
        .mods
        .iter()
        .filter(|m| {
            m.source_kind == "custom" && !m.is_in_modding && !data.contains(&m.name.to_lowercase())
        })
        .cloned()
        .collect();
    let mut folders: Vec<(String, Vec<SelectionMod>)> = Vec::new();
    for m in &eligible {
        let dir = comparable(&m.mod_directory);
        if let Some((_, mods)) = folders.iter_mut().find(|(d, _)| d == &dir) {
            mods.push(m.clone())
        } else {
            folders.push((dir, vec![m.clone()]));
        }
    }
    // Each folder with its real spellings: the compared form is lowercased and cannot be listed on Linux.
    let emitted: Vec<(String, Vec<String>)> = {
        let mut dirs: Vec<(String, Vec<String>)> = Vec::new();
        for m in args
            .mods
            .iter()
            .filter(|m| m.source_kind == "custom" && !m.is_in_modding)
        {
            let d = comparable(&m.mod_directory);
            let real = crate::file_identity::node_resolve(&m.mod_directory);
            match dirs.iter_mut().find(|(dir, _)| dir == &d) {
                Some((_, spellings)) if spellings.contains(&real) => {}
                Some((_, spellings)) => spellings.push(real),
                None => dirs.push((d, vec![real])),
            }
        }
        dirs
    };
    let mut staged = Vec::<String>::new();
    let mut reasons = Vec::<(String, String)>::new();
    let mut names: HashSet<String> = args
        .mods
        .iter()
        .filter(|m| m.source_kind == "workshop" && !data.contains(&m.name.to_lowercase()))
        .map(|m| m.name.to_lowercase())
        .collect();
    for (dir, mods) in &folders {
        if let Some(m) = mods.iter().find(|m| has_visuals(&m.path)) {
            staged.push(dir.clone());
            reasons.push((dir.clone(), format!("holds the optimizable mod {}", m.name)));
            for item in mods {
                names.insert(item.name.to_lowercase());
            }
        }
    }
    loop {
        let mut changed = false;
        for (dir, spellings) in &emitted {
            if staged.contains(dir) {
                continue;
            }
            let clash = spellings.iter().flat_map(|real| pack_names(real)).find(|n| names.contains(n));
            if let Some(clash) = clash {
                staged.push(dir.clone());
                reasons.push((
                    dir.clone(),
                    format!("holds {clash}, which is staged from another source"),
                ));
                if let Some((_, mods)) = folders.iter().find(|(d, _)| d == dir) {
                    for m in mods {
                        names.insert(m.name.to_lowercase());
                    }
                }
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mods = eligible
        .into_iter()
        .filter(|m| staged.contains(&comparable(&m.mod_directory)))
        .collect();
    Ok(SelectionResult {
        mods,
        staged_directories: staged,
        folder_reasons: reasons,
    })
}
#[specta::specta]
pub async fn workshop_optimizer_select_custom_folders(
    _ctx: CommandContext,
    args: SelectionArgs,
) -> Result<SelectionResult, CommandError> {
    select(args)
}
#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![workshop_optimizer_select_custom_folders]
}

#[cfg(test)]
#[path = "selection_tests.rs"]
mod tests;
