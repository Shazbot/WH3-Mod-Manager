//! `references.ts` and what is built on it. This module is `prepareReferenceEnvironment` and `resolveReferenceAsset`: the
//! packs a request looks things up
//! in, in load order, with the entries they provide for each path. Packs are opened once; their indexes are shared
//! between threads and their files are reopened as needed, at most [`files::MAX_OPEN_FILES`] at a time.

pub mod disk;
pub mod files;
pub mod graph;
pub mod incoming;
pub mod localization;
pub mod materials;
pub mod rows;
pub mod store;
pub mod units;
pub mod visual_roots;
pub mod xml;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rayon::prelude::*;

use whmm_core::pack::PackGame;

use crate::context::Context;
use crate::discovery::{
    discover_game_folders, parse_manifest_pack_names, validate_manifest_pack_name,
};
use crate::error::{AutomationError, Code, Result};
use crate::pack_access::{open_pack, ClosedPack};
use crate::policy::{
    self, normalize_internal_pack_path, normalize_pack_file_path, pack_file_path_key,
};
use crate::tables::parse_db_table_path;
use crate::value::Value;

use files::FilePool;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    Mod,
    Vanilla,
}

impl ProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderKind::Mod => "mod",
            ProviderKind::Vanilla => "vanilla",
        }
    }
}

/// A pack of the load order; a provider's position in [`Environment::providers`] is its priority.
pub struct Provider {
    pub pack: Arc<ClosedPack>,
    pub kind: ProviderKind,
}

/// One entry that provides a path: `providers[provider].pack.index().entries[entry]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Candidate {
    pub provider: u32,
    pub entry: u32,
}

/// Lists by key, iterated in the order the keys were first added.
#[derive(Debug)]
pub struct OrderedLists<T> {
    lists: Vec<(String, Vec<T>)>,
    by_key: HashMap<String, usize>,
}

impl<T> Default for OrderedLists<T> {
    fn default() -> Self {
        Self {
            lists: Vec::new(),
            by_key: HashMap::new(),
        }
    }
}

impl<T> OrderedLists<T> {
    fn push(&mut self, key: &str, value: T) {
        match self.by_key.get(key) {
            Some(&position) => self.lists[position].1.push(value),
            None => {
                self.by_key.insert(key.to_string(), self.lists.len());
                self.lists.push((key.to_string(), vec![value]));
            }
        }
    }

    /// Empty for a key nothing was added to.
    pub fn get(&self, key: &str) -> &[T] {
        self.by_key
            .get(key)
            .map_or(&[], |&position| &self.lists[position].1)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &[T])> {
        self.lists
            .iter()
            .map(|(key, values)| (key.as_str(), values.as_slice()))
    }
}

/// `ReferenceEnvironment`, without the per-request caches of the table and model readers.
pub struct Environment {
    pub providers: Vec<Provider>,
    /// The files that outputs must differ from.
    pub source_paths: Vec<String>,
    pub diagnostics: Vec<Value>,
    pub complete: bool,
    /// Candidates by path key, lowest priority first.
    pub assets: OrderedLists<Candidate>,
    /// DB table files by logical table name (`db\<table>`).
    pub db_files: OrderedLists<Candidate>,
    /// Only visual assets, DB tables and loc files are indexed; other paths are searched when asked for.
    pub visuals_only: bool,
    pub files: FilePool,
}

/// What [`prepare`] is asked for.
#[derive(Default)]
pub struct Inputs<'a> {
    pub mod_packs: Vec<&'a str>,
    pub vanilla_packs: Vec<&'a str>,
    pub game_data: Option<&'a str>,
    pub with_vanilla: bool,
    pub visuals_only: bool,
    /// Packs another environment of the request has opened are taken from it, so that what was decoded from them is
    /// shared by stores made with [`store::Store::sharing`].
    pub reuse: Option<&'a Environment>,
}

/// The manifest lists a `local_*.pack` per language and the game loads one of them. The Node tools load them all, so the
/// last language wins; here only English is kept, or the first listed one without it.
fn one_language(names: Vec<String>) -> Vec<String> {
    let language = |name: &String| {
        let leaf = name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(name)
            .to_lowercase();
        leaf.starts_with("local_").then_some(leaf)
    };
    let kept = names
        .iter()
        .position(|name| language(name).as_deref() == Some("local_en.pack"))
        .or_else(|| names.iter().position(|name| language(name).is_some()));
    names
        .iter()
        .enumerate()
        .filter(|(index, name)| language(name).is_none() || Some(*index) == kept)
        .map(|(_, name)| name.clone())
        .collect()
}

fn resolve_child(directory: &str, name: &str) -> String {
    policy::resolve(&std::path::Path::new(directory).join(name).to_string_lossy())
}

/// `path.relative(directory, child)` leaves the directory.
fn escapes(directory: &str, child: &str) -> bool {
    !std::path::Path::new(child).starts_with(directory)
}

fn open_all(
    context: &Context,
    paths: &[String],
    reuse: Option<&Environment>,
) -> Result<Vec<Arc<ClosedPack>>> {
    let known: HashMap<&str, &Arc<ClosedPack>> = reuse
        .iter()
        .flat_map(|environment| &environment.providers)
        .map(|provider| (provider.pack.path(), &provider.pack))
        .collect();
    let opened: Vec<Result<Arc<ClosedPack>>> = paths
        .par_iter()
        .map(|path| {
            context.cancel.check()?;
            if !known.is_empty() {
                let canonical = context.policy.assert_read_path(path)?;
                if let Some(pack) = known.get(canonical.as_str()) {
                    return Ok((*pack).clone());
                }
            }
            Ok(Arc::new(open_pack(context, path)?.close()))
        })
        .collect();
    let mut seen = HashSet::new();
    let mut packs = Vec::with_capacity(opened.len());
    for pack in opened {
        let pack = pack?;
        let path = pack.path();
        let key = if cfg!(windows) {
            path.to_lowercase()
        } else {
            path.to_string()
        };
        if seen.insert(key) {
            packs.push(pack);
        }
    }
    Ok(packs)
}

/// `prepareReferenceEnvironment`.
pub fn prepare(context: &Context, inputs: &Inputs) -> Result<Environment> {
    let discovered = match inputs.game_data {
        Some(path) => Some(path.to_string()),
        None if inputs.with_vanilla => Some(discover_game_folders(context)?.data_path),
        None => None,
    };
    let mut vanilla: Vec<String> = inputs.vanilla_packs.iter().map(|p| p.to_string()).collect();
    let mut manifest_paths = Vec::new();
    let mut manifest_source = None;
    if let Some(game_data) = discovered.filter(|p| !p.is_empty()) {
        let data = context.policy.assert_read_path(&game_data)?;
        let (manifest, bytes) = context
            .policy
            .read_file(&resolve_child(&data, "manifest.txt"))?;
        let names = parse_manifest_pack_names(&String::from_utf8_lossy(&bytes));
        if names.is_empty() {
            return Err(AutomationError::new(
                Code::Validation,
                format!("No base game packs listed in {manifest}"),
            ));
        }
        for name in &names {
            let resolved = resolve_child(&data, validate_manifest_pack_name(name)?);
            if escapes(&data, &resolved) {
                return Err(AutomationError::new(
                    Code::Validation,
                    format!(
                        "Manifest pack name escapes the game data folder: {}",
                        Value::from(name).to_json()
                    ),
                ));
            }
            manifest_paths.push(resolved);
        }
        vanilla.extend(
            one_language(names)
                .iter()
                .map(|name| resolve_child(&data, name))
                .filter(|path| context.pack_game != PackGame::Troy || std::path::Path::new(path).is_file()),
        );
        manifest_source = Some(resolve_child(&data, "manifest.txt"));
    }

    let mod_paths: Vec<String> = inputs.mod_packs.iter().map(|p| p.to_string()).collect();
    let vanilla = open_all(context, &vanilla, inputs.reuse)?;
    let mods = open_all(context, &mod_paths, inputs.reuse)?;

    let providers: Vec<Provider> = vanilla
        .into_iter()
        .map(|pack| (pack, ProviderKind::Vanilla))
        .chain(mods.into_iter().map(|pack| (pack, ProviderKind::Mod)))
        .map(|(pack, kind)| Provider { pack, kind })
        .collect();

    // The keys are made in parallel and merged in load order.
    let keys: Vec<Vec<String>> = providers
        .iter()
        .map(|provider| {
            context.cancel.check()?;
            Ok(provider
                .pack
                .index()
                .entries
                .par_iter()
                .map(|entry| pack_file_path_key(&entry.name))
                .collect())
        })
        .collect::<Result<_>>()?;
    let mut assets = OrderedLists::default();
    let mut db_files = OrderedLists::default();
    for (provider, keys) in keys.into_iter().enumerate() {
        context.cancel.check()?;
        for (entry, key) in keys.into_iter().enumerate() {
            let table = key
                .starts_with("db\\")
                .then(|| parse_db_table_path(&key))
                .flatten()
                .filter(|parsed| parsed.folder == "db");
            if inputs.visuals_only && !is_visual(&key) && table.is_none() && !key.ends_with(".loc")
            {
                continue;
            }
            let candidate = Candidate {
                provider: provider as u32,
                entry: entry as u32,
            };
            if let Some(table) = table {
                db_files.push(&format!("db\\{}", table.name), candidate);
            }
            assets.push(&key, candidate);
        }
    }

    let mut source_paths: Vec<String> = providers
        .iter()
        .map(|p| p.pack.path().to_string())
        .collect();
    source_paths.extend(manifest_paths);
    source_paths.extend(manifest_source);
    let mut seen = HashSet::new();
    source_paths.retain(|path| seen.insert(path.clone()));
    Ok(Environment {
        providers,
        source_paths,
        diagnostics: Vec::new(),
        complete: true,
        assets,
        db_files,
        visuals_only: inputs.visuals_only,
        files: FilePool::default(),
    })
}

/// `getVisualsFileExtension` is defined for the path.
fn is_visual(key: &str) -> bool {
    [
        ".xml.material",
        ".variantmeshdefinition",
        ".wsmodel",
        ".rigid_model_v2",
        ".dds",
    ]
    .iter()
    .any(|extension| key.ends_with(extension))
}

/// `toVariantMeshDefinitionPath`.
pub(crate) fn variant_mesh_definition_path(value: &str) -> String {
    let mut path = normalize_pack_file_path(value);
    if path.is_empty() {
        return path;
    }
    if !path.to_lowercase().ends_with(".variantmeshdefinition") {
        path.push_str(".variantmeshdefinition");
    }
    let lower = path.to_lowercase();
    if !lower.starts_with("variantmeshes\\") {
        path = format!("variantmeshes\\variantmeshdefinitions\\{path}");
    } else if !lower.starts_with("variantmeshes\\variantmeshdefinitions\\") {
        let leaf = path.rsplit('\\').next().unwrap_or(&path);
        path = format!("variantmeshes\\variantmeshdefinitions\\{leaf}");
    }
    normalize_pack_file_path(&path)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Missing,
    Found,
    Ambiguous,
}

pub struct Resolution {
    pub path: String,
    pub key: String,
    pub status: Status,
    /// Every provider of the path, lowest priority first.
    pub candidates: Vec<Candidate>,
}

impl Resolution {
    /// The first entry of the highest provider.
    pub fn winner(&self) -> Option<Candidate> {
        winner_of(&self.candidates)
    }

    pub fn shadowed(&self) -> impl Iterator<Item = &Candidate> {
        let highest = self.candidates.last().map(|c| c.provider);
        self.candidates
            .iter()
            .filter(move |c| Some(c.provider) < highest)
    }
}

/// The entry that wins among candidates in priority order: the first one of the highest provider.
pub fn winner_of(candidates: &[Candidate]) -> Option<Candidate> {
    let highest = candidates.last()?.provider;
    candidates.iter().find(|c| c.provider == highest).copied()
}

/// Whether the highest provider has more than one entry for the path.
pub fn is_ambiguous(candidates: &[Candidate]) -> bool {
    let highest = candidates.last().map(|c| c.provider);
    candidates
        .iter()
        .filter(|c| Some(c.provider) == highest)
        .count()
        > 1
}

/// `resolveReferenceAsset`.
pub fn resolve_asset(
    environment: &Environment,
    requested: &str,
    allow_vmd_fallback: bool,
) -> Result<Resolution> {
    let mut path = normalize_internal_pack_path(requested)?;
    let mut key = pack_file_path_key(&path);
    let mut candidates = environment.assets.get(&key).to_vec();
    let leaf = path.rsplit('\\').next().unwrap_or(&path);
    let has_extension = leaf.rsplit_once('.').is_some_and(|(_, extension)| {
        !extension.is_empty()
            && extension
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    });
    if candidates.is_empty() && allow_vmd_fallback && !has_extension {
        path = normalize_internal_pack_path(&variant_mesh_definition_path(&path))?;
        key = pack_file_path_key(&path);
        candidates = environment.assets.get(&key).to_vec();
    }
    // A sparse environment still reports the providers of a path it did not index.
    if environment.visuals_only
        && candidates.is_empty()
        && !is_visual(&key)
        && !key.starts_with("db\\")
        && !key.ends_with(".loc")
    {
        for (provider, source) in environment.providers.iter().enumerate() {
            let found = source.pack.index().entries.iter().enumerate();
            candidates.extend(
                found
                    .filter(|(_, entry)| pack_file_path_key(&entry.name) == key)
                    .map(|(entry, _)| Candidate {
                        provider: provider as u32,
                        entry: entry as u32,
                    }),
            );
        }
    }
    let status = match candidates.is_empty() {
        true => Status::Missing,
        false if is_ambiguous(&candidates) => Status::Ambiguous,
        false => Status::Found,
    };
    Ok(Resolution {
        path,
        key,
        status,
        candidates,
    })
}

#[cfg(test)]
mod tests;
