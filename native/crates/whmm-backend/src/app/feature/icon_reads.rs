//! `readIconLoadsFromPacks` (T8b): the icons the Skills and Technology models point at, read from their packs and put in the
//! icon registry. (The Unit Viewer, Buildings and Ancillaries builds read their own.)
use std::collections::HashSet;

use whmm_core::pack::PackGame;
use whmm_features::icons::{normalize_icon_path, IconLoad};
use whmm_features::input::SortedPack;

use crate::app::state::AppState;
use crate::error::CommandError;
use crate::visuals_session::mime_type;

/// Reads and registers the icons of `loads`; the new icon generation, `None` for no loads. A pack that cannot be read is
/// skipped.
pub(crate) async fn read_icon_loads(
    state: &AppState,
    loads: Vec<IconLoad>,
    game: &str,
) -> Result<Option<u32>, CommandError> {
    if loads.is_empty() {
        return Ok(None);
    }
    let game = PackGame::from_id(game).ok_or_else(|| CommandError::internal(format!("Unsupported game {game}")))?;
    let icons = tokio::task::spawn_blocking(move || read_icons(&loads, game))
        .await
        .map_err(|error| CommandError::internal(error.to_string()))?;
    Ok(Some(state.feature.icons.register(icons)))
}

fn read_icons(loads: &[IconLoad], game: PackGame) -> Vec<(String, Vec<u8>, String)> {
    // packs in first-seen order, as `groupIconLoadsByPack`
    let mut by_pack: Vec<(&str, Vec<&str>)> = Vec::new();
    for load in loads {
        match by_pack.iter_mut().find(|(pack, _)| *pack == load.pack_path) {
            Some((_, paths)) => paths.push(&load.path),
            None => by_pack.push((&load.pack_path, vec![&load.path])),
        }
    }
    let mut icons = Vec::new();
    for (pack_path, paths) in by_pack {
        let pack = match SortedPack::open(pack_path, game) {
            Ok(pack) => pack,
            Err(error) => {
                log::error!("icon packs: skipping unreadable pack {pack_path}: {error}");
                continue;
            }
        };
        let normalised: Vec<String> = paths.iter().map(|path| normalize_icon_path(path)).collect();
        let wanted: HashSet<&str> = normalised.iter().map(String::as_str).collect();
        let files = pack.read_files_normalized(&wanted);
        for (path, key) in paths.iter().zip(&normalised) {
            if let Some(bytes) = files.get(key) {
                icons.push(((*path).to_owned(), bytes.clone(), mime_type(path).to_owned()));
            }
        }
    }
    icons
}
