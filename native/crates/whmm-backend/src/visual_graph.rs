//! The walk over the files a visual file refers to: variant mesh definition, wsmodel, material, model and texture.
//! Shared by the low-detail protection and the units viewer's look-change scan.
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use rayon::prelude::*;
use whmm_automation::cache::MemoryCache;
use whmm_automation::policy::{normalize_internal_pack_path, pack_file_path_key, FilesystemPolicy};
use whmm_automation::references::disk::DiskReferences;
use whmm_automation::references::graph::path_extension;
use whmm_automation::references::store::{is_fatal, ModelError, Store};
use whmm_automation::references::{resolve_asset, winner_of, Candidate};
use whmm_automation::{AutomationError, CancelToken, Code, Context};
use whmm_core::pack::PackGame;
use whmm_features::low_detail::BuildError;

const VISUAL_EXTENSIONS: [&str; 5] = [
    ".variantmeshdefinition",
    ".wsmodel",
    ".xml.material",
    ".rigid_model_v2",
    ".dds",
];
/// The [`path_extension`]s of the files read as XML for the files they name.
pub(crate) const XML_KINDS: [&str; 3] = ["variantmeshdefinition", "wsmodel", "xml.material"];
/// Far more than the game and any set of mods hold: reaching it means the walk cannot be trusted.
const MAX_FILES: usize = 2_000_000;
const MEMORY_MIB: u64 = 256;

pub(crate) fn failed(error: AutomationError) -> BuildError {
    match error.code {
        Code::Cancelled => BuildError::Canceled,
        _ => BuildError::Failed(error.message),
    }
}

pub(crate) fn is_visual(key: &str) -> bool {
    VISUAL_EXTENSIONS
        .iter()
        .any(|extension| key.ends_with(extension))
}

/// The files each file refers to, and how many references led nowhere or could not be read.
#[derive(Default)]
pub(crate) struct Graph {
    pub(crate) children: HashMap<String, Vec<String>>,
    /// What each path (and whether it may name a variant mesh definition) led to.
    resolved: HashMap<(String, bool), Option<String>>,
    pub(crate) missing: usize,
}

impl Graph {
    /// The key of the visual file `path` names; a `fallback` path without an extension may name a unit's variant mesh
    /// definition. Other files can't be shrunk or lead anywhere, and `resolve_asset` searches every pack for them.
    pub(crate) fn key(&mut self, store: &Store, path: &str, fallback: bool) -> Option<String> {
        let Ok(normalized) = normalize_internal_pack_path(path) else {
            self.missing += 1;
            return None;
        };
        let wanted = (pack_file_path_key(&normalized), fallback);
        if let Some(known) = self.resolved.get(&wanted) {
            return known.clone();
        }
        let named = !is_visual(&wanted.0);
        if named
            && !(fallback
                && !wanted
                    .0
                    .rsplit('\\')
                    .next()
                    .unwrap_or_default()
                    .contains('.'))
        {
            return None;
        }
        let found = resolve_asset(&store.env, path, fallback)
            .ok()
            .filter(|resolved| resolved.winner().is_some());
        let found = found.map(|resolved| resolved.key);
        if found.is_none() {
            self.missing += 1;
        }
        self.resolved.insert(wanted, found.clone());
        found
    }

    /// Adds everything reachable from `starts`, a level at a time.
    pub(crate) fn walk(
        &mut self,
        store: &Store,
        starts: Vec<String>,
        canceled: &(dyn Fn() -> bool + Sync),
    ) -> Result<(), BuildError> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut level: Vec<String> = starts
            .into_iter()
            .filter(|key| seen.insert(key.clone()))
            .collect();
        while !level.is_empty() {
            let mut next = Vec::new();
            for chunk in level.chunks(256) {
                if canceled() {
                    store.context.cancel.cancel();
                    return Err(BuildError::Canceled);
                }
                let read: Vec<(&String, Result<Option<Vec<String>>, AutomationError>)> = chunk
                    .par_iter()
                    .map(|key| (key, references_of(store, key)))
                    .collect();
                for (key, references) in read {
                    let references = match references {
                        Ok(Some(references)) => references,
                        Ok(None) => Vec::new(),
                        Err(error) if is_fatal(&error) => return Err(failed(error)),
                        Err(_) => {
                            self.missing += 1;
                            Vec::new()
                        }
                    };
                    let children: Vec<String> = references
                        .iter()
                        .filter_map(|path| self.key(store, path, false))
                        .collect();
                    next.extend(
                        children
                            .iter()
                            .filter(|child| seen.insert((*child).clone()))
                            .cloned(),
                    );
                    self.children.insert(key.clone(), children);
                }
                if seen.len() > MAX_FILES {
                    return Err(BuildError::Failed(
                        "The mods refer to more files than can be followed".to_owned(),
                    ));
                }
            }
            level = next;
        }
        Ok(())
    }

    /// `seeds` and all they lead to.
    pub(crate) fn closure(&self, seeds: impl IntoIterator<Item = String>) -> HashSet<String> {
        let mut found = HashSet::new();
        let mut queue: Vec<String> = seeds.into_iter().collect();
        while let Some(key) = queue.pop() {
            if found.insert(key.clone()) {
                queue.extend(self.children.get(&key).into_iter().flatten().cloned());
            }
        }
        found
    }

    /// `targets` and all that leads to them.
    pub(crate) fn reaching(&self, targets: &[String]) -> HashSet<String> {
        let mut parents = HashMap::<&String, Vec<&String>>::new();
        for (parent, children) in &self.children {
            for child in children {
                parents.entry(child).or_default().push(parent);
            }
        }
        let mut found = HashSet::new();
        let mut queue: Vec<&String> = targets.iter().collect();
        while let Some(key) = queue.pop() {
            if found.insert(key.clone()) {
                queue.extend(parents.get(key).into_iter().flatten().copied());
            }
        }
        found
    }
}

/// The paths the file that wins `key` names; `None` for a file that names none.
pub(crate) fn references_of(
    store: &Store,
    key: &str,
) -> Result<Option<Vec<String>>, AutomationError> {
    let Some(source) = winner_of(store.env.assets.get(key)) else {
        return Ok(None);
    };
    references_of_entry(store, source)
}

/// [`references_of`] for one entry.
pub(crate) fn references_of_entry(
    store: &Store,
    source: Candidate,
) -> Result<Option<Vec<String>>, AutomationError> {
    Ok(match path_extension(store.entry_name(source)).as_str() {
        kind if XML_KINDS.contains(&kind) => {
            let extraction = store.scan_extraction(source)?;
            if let Some(error) = &extraction.error {
                return Err(AutomationError::invalid(error.clone()));
            }
            Some(
                extraction
                    .references
                    .iter()
                    .map(|reference| reference.path.clone())
                    .collect(),
            )
        }
        "rigid_model_v2" => {
            let model = store.scan_model(source).map_err(|error| match error {
                ModelError::Codec(error) => AutomationError::invalid(error.message),
                ModelError::Other(error) => error,
            })?;
            let textures = model
                .parts()
                .flat_map(|part| part.textures.iter().flatten());
            Some(
                textures
                    .map(|texture| texture.path.clone())
                    .filter(|path| !path.trim().is_empty())
                    .collect(),
            )
        }
        _ => None,
    })
}

/// A context for reading packs, sharing the reference files of the headless tools.
pub(crate) fn context(game: PackGame, user_data: &Path) -> Context {
    let mut context = Context::new(FilesystemPolicy::new(None, None, CancelToken::default()));
    context.pack_game = game;
    // the reference files on disk are used only along with a memory cache
    context.set_cache(Arc::new(MemoryCache::new(MEMORY_MIB, false)));
    context.disk = DiskReferences::new(Some(&user_data.to_string_lossy()), None);
    context
}
