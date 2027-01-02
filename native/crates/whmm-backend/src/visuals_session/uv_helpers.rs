//! The four Unit Viewer preview helpers on Rust (S17-1c, option B of the audit): the variant mesh catalog, the animation
//! bin clips, the skeleton (with the tech fallback) and the faction-colour mask bindings.
//!
//! They read through a small *Unit Viewer helper session* of their own, opened by the adapter whenever the Unit Viewer
//! catalog creates its session (same id). It holds the snapshot the TypeScript read from `appData` on every call: the game,
//! the asset pack list, the vanilla pack names, the data folder and the vanilla pack index to narrow with. The TypeScript
//! asset cache (`getUnitViewerAsset`, the `whmm://unit-asset` protocol, icons) is not involved; the helpers read XML,
//! `.bin` and `.anim` files, so nothing is cached except the catalogs (as in the TypeScript).
//!
//! **Pack order.** `assetPackPaths` is today's list (the vanilla packs of `allVanillaPackNames` minus the `audio_`,
//! `movies`, `terrain` and `tile` prefixes, then the mods reversed). A read walks it *reversed*, like
//! `narrowUnitViewerAssetPackPaths`: the first sorted mod, the other mods, then the vanilla packs from the last of the
//! manifest back (D-PRIORITY). The walk is narrowed through the vanilla pack index (`select_pack_paths_to_search`) when
//! it is confirmed, and is the whole list otherwise. Within a pack the candidates are the path and the path with
//! `.png`, `.webp` and `.jpg`, in that order. Unreadable packs are skipped (D-UNREADABLE). At most [`MAX_SESSIONS`]
//! helper sessions are kept; `visuals_reset` drops them.
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Deserializer, Serialize};
use whmm_core::js::lower;
use whmm_core::pack::PackGame;
use whmm_core::vanilla_pack_index::query::{files_under_prefix, select_pack_paths_to_search};
use whmm_features::visuals::dependencies::{
    get_supported_visual_dependency_extension, get_supported_visual_references, get_visual_material_faction_textures,
    normalize_pack_file_path_key, SupportedExtension,
};
use whmm_features::visuals::faction_mask::faction_mask_binding;
use whmm_features::visuals::files::decode_packed_file_text;
use whmm_features::visuals::normalize_pack_file_path;
use whmm_features::visuals::tw_anim_bin::{
    extract_bin_anim_clip_paths, list_bin_animations, pick_bin_standing_entry, AnimationProfile, BinAnimation,
};
use whmm_features::visuals::tw_anim_skeleton::{find_tech_animation_fallback, parse_tw_anim_skeleton, TwAnimBone};
use whmm_features::visuals::variant_mesh::{build_variant_mesh_catalog, ReadResult, VariantMeshCatalog};

use super::lock;
use super::resolve::{load_pack_index, PackIndex};
use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::vanilla_cache::CacheRegistry;
use crate::vanilla_pack_cache::{resolve_index, VanillaPackIndexArg};
use crate::Backend;

/// Helper sessions kept (like the Unit Viewer).
pub(crate) const MAX_SESSIONS: usize = 2;
const EXPIRED: &str = "Unit Viewer session expired";
const MISSING_PATH: &str = "Missing variantmeshdefinition path";

// ---------------------------------------------------------------------------------------------------------------
// Pure rules

/// `getUnitViewerAssetCandidates`: the path, then the path (an image extension stripped) with `.png`, `.webp`, `.jpg`.
pub(super) fn asset_candidates(normalized_path: &str) -> Vec<String> {
    let lowered = lower(normalized_path);
    let stripped_len = [".png", ".webp", ".jpg", ".jpeg"]
        .iter()
        .find(|ext| lowered.ends_with(*ext))
        .map_or(normalized_path.len(), |ext| normalized_path.len() - ext.len());
    // The extension is ASCII, so the byte length of the lower-cased suffix equals the original's.
    let without_extension = normalized_path.get(..stripped_len).unwrap_or(normalized_path);
    let mut candidates: Vec<String> = Vec::with_capacity(4);
    for candidate in [
        normalized_path.to_string(),
        format!("{without_extension}.png"),
        format!("{without_extension}.webp"),
        format!("{without_extension}.jpg"),
    ] {
        if !candidates.contains(&candidate) {
            candidates.push(candidate);
        }
    }
    candidates
}

/// `nodePath.basename` for either separator.
pub(super) fn base_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// `/\\tech\\[^\\]+\.anim$/i` over a normalized path.
fn is_tech_animation(normalized: &str) -> bool {
    let lowered = lower(normalized);
    let Some(slash) = lowered.rfind('\\') else { return false };
    let (folder, file) = (&lowered[..slash], &lowered[slash + 1..]);
    folder.ends_with("\\tech") && file.ends_with(".anim") && file.len() > ".anim".len()
}

/// `/^[\w.-]+$/`.
fn is_table_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
}

// ---------------------------------------------------------------------------------------------------------------
// Sessions

struct Asset {
    bytes: Vec<u8>,
    /// The pack's own spelling.
    resolved_path: String,
}

pub(crate) struct UvHelperSession {
    id: String,
    /// The catalog session a side session of "Visualize by mod" belongs to. Side sessions don't count towards
    /// [`MAX_SESSIONS`] and go with their parent.
    parent: Option<String>,
    game: PackGame,
    /// Today's order (see the module comment).
    pub(super) asset_pack_paths: Vec<String>,
    /// `allVanillaPackNames`, lower-cased.
    pub(super) vanilla_pack_names: HashSet<String>,
    pub(super) vanilla_index: Option<VanillaPackIndexArg>,
    indexes: Mutex<HashMap<String, Arc<PackIndex>>>,
    catalogs: Mutex<HashMap<String, Arc<VariantMeshCatalog>>>,
    /// Packs already reported as unreadable.
    reported: Mutex<HashSet<String>>,
    /// The raw-byte asset cache and the reads in flight (S18-1, `uv_assets.rs`).
    pub(super) assets: super::uv_assets::AssetStore,
    /// The tables found in `.animpack` bundles.
    pub(super) animation_bundles: super::uv_anim_tables::AnimationBundles,
    /// The mods the catalog was built for (T3c): a model the backend lost is rebuilt from them. Empty for a session opened
    /// by the bare `unit_viewer_helper_session_open` command.
    pub(crate) enabled_mods: Vec<crate::app::feature::ModArg>,
}

impl UvHelperSession {
    pub(super) fn pack_index(&self, path: &str) -> Option<Arc<PackIndex>> {
        load_pack_index(self.game, path, &self.indexes, &|message| {
            if lock(&self.reported).insert(format!("{path}\n{message}")) {
                log::warn!("Unit Viewer helpers skipped {path}: {message}");
            }
        })
    }

    /// `narrowUnitViewerAssetPackPaths`: highest priority first, narrowed with the vanilla index when it is confirmed.
    pub(super) fn narrowed_pack_paths(&self, registry: &CacheRegistry, normalized_paths: &[String]) -> Vec<String> {
        let by_priority: Vec<String> = self.asset_pack_paths.iter().rev().cloned().collect();
        let used = resolve_index(registry, self.vanilla_index.as_ref());
        let Some(index) = used.index() else { return by_priority };
        let files: Vec<String> = normalized_paths.iter().flat_map(|path| asset_candidates(path)).collect();
        select_pack_paths_to_search(index, &files, &by_priority, &self.vanilla_pack_names)
    }

    /// `getUnitViewerAsset`: the first pack, in priority order, that holds any candidate of the path, through the
    /// session's asset cache (a copy of the cached bytes).
    fn read_asset(&self, registry: &CacheRegistry, requested_path: &str) -> Option<Asset> {
        let cached = self.fetch(registry, &[requested_path.to_string()]).pop().flatten()?;
        Some(Asset { bytes: cached.bytes.to_vec(), resolved_path: cached.resolved_path.clone() })
    }

    fn read_text(&self, registry: &CacheRegistry, requested_path: &str) -> Option<String> {
        self.read_asset(registry, requested_path).map(|asset| decode_packed_file_text(&asset.bytes))
    }

    /// The files of the session under a tech folder, for `findTechAnimationFallback`.
    fn tech_folder_files(&self, registry: &CacheRegistry, folder: &str) -> Vec<String> {
        let session_pack_names: HashSet<String> =
            self.asset_pack_paths.iter().map(|path| lower(base_name(path))).collect();
        let vanilla_files: Option<Vec<String>> =
            resolve_index(registry, self.vanilla_index.as_ref()).index().map(|index| {
                files_under_prefix(index, folder)
                    .into_iter()
                    .filter(|(_, pack_name)| session_pack_names.contains(&lower(pack_name)))
                    .map(|(path, _)| String::from_utf16_lossy(&path))
                    .collect()
            });
        let mut available = vanilla_files.clone().unwrap_or_default();
        let folder_lower = lower(folder);
        for pack_path in &self.asset_pack_paths {
            if vanilla_files.is_some() && self.vanilla_pack_names.contains(&lower(base_name(pack_path))) {
                continue;
            }
            let Some(pack) = self.pack_index(pack_path) else { continue };
            available.extend(pack.names().filter(|name| lower(name).starts_with(&folder_lower)).map(str::to_string));
        }
        available
    }
}

/// The open helper sessions, oldest created first (the TypeScript `unitViewerSessions` evicts the oldest `createdAt`).
#[derive(Default)]
pub(crate) struct UvHelperSessions {
    sessions: Mutex<Vec<Arc<UvHelperSession>>>,
}

impl UvHelperSessions {
    /// A new session goes last (a reopened id is a new session); a third catalog session drops the oldest, and its
    /// side sessions with it.
    fn insert(&self, session: UvHelperSession) -> Arc<UvHelperSession> {
        let session = Arc::new(session);
        let mut sessions = lock(&self.sessions);
        sessions.retain(|existing| existing.id != session.id && existing.parent.as_ref() != Some(&session.id));
        sessions.push(session.clone());
        while sessions.iter().filter(|s| s.parent.is_none()).count() > MAX_SESSIONS {
            let Some(oldest) = sessions.iter().position(|s| s.parent.is_none()) else { break };
            let removed = sessions.remove(oldest);
            sessions.retain(|s| s.parent.as_ref() != Some(&removed.id));
        }
        session
    }

    /// Opens a side session of `parent_id` over other packs, unless it is open already. `false`: the parent expired.
    pub(crate) fn open_child(
        &self,
        parent_id: &str,
        child_id: &str,
        asset_pack_paths: Vec<String>,
        enabled_mods: Vec<crate::app::feature::ModArg>,
    ) -> bool {
        let mut sessions = lock(&self.sessions);
        let Some(parent) = sessions.iter().find(|s| s.id == parent_id).cloned() else { return false };
        if !sessions.iter().any(|s| s.id == child_id) {
            sessions.push(Arc::new(UvHelperSession {
                id: child_id.to_owned(),
                parent: Some(parent_id.to_owned()),
                game: parent.game,
                asset_pack_paths,
                vanilla_pack_names: parent.vanilla_pack_names.clone(),
                vanilla_index: parent.vanilla_index.clone(),
                indexes: Mutex::default(),
                catalogs: Mutex::default(),
                reported: Mutex::default(),
                assets: Default::default(),
                animation_bundles: Default::default(),
                enabled_mods,
            }));
        }
        true
    }

    /// A lookup is not a use: it does not change the order.
    pub(crate) fn get(&self, id: &str) -> Option<Arc<UvHelperSession>> {
        lock(&self.sessions).iter().find(|session| session.id == id).cloned()
    }

    pub(crate) fn clear(&self) {
        lock(&self.sessions).clear();
    }

    #[cfg(test)]
    pub(crate) fn ids(&self) -> Vec<String> {
        lock(&self.sessions).iter().map(|session| session.id.clone()).collect()
    }
}

#[cfg(test)]
impl crate::backend::Shared {
    /// The session of the tests (id `uv`).
    pub(crate) fn uv_helpers_for_test(&self) -> Arc<UvHelperSession> {
        self.uv_helper_sessions.get("uv").expect("the test opened session uv")
    }
}

pub(super) fn session_of(ctx: &CommandContext, id: &str) -> Option<Arc<UvHelperSession>> {
    ctx.backend().shared.uv_helper_sessions.get(id)
}

/// A field that tells `null` (kept as `Some(Null)`) from an absent one (`None`).
pub(crate) fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<serde_json::Value>, D::Error> {
    serde_json::Value::deserialize(deserializer).map(Some)
}

// ---------------------------------------------------------------------------------------------------------------
// unit_viewer_helper_session_open

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerHelperSessionOpenArgs {
    /// The Unit Viewer session id (`randomUUID()` of `getUnitViewerCatalog`).
    pub session_id: String,
    pub game: String,
    /// Today's list: the vanilla packs minus the audio, movies, terrain and tile ones, then the mods reversed.
    pub asset_pack_paths: Vec<String>,
    /// `allVanillaPackNames` (the manifest's, any case).
    pub vanilla_pack_names: Vec<String>,
    pub data_folder: String,
    /// What `resolveMainVanillaPackIndex` answered at open time (`null` when no index can exist).
    #[serde(default)]
    #[specta(optional)]
    pub vanilla_pack_index: Option<VanillaPackIndexArg>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerHelperSessionOpenResult {
    pub success: bool,
}

#[cfg(any(test, feature = "test-harness"))]
/// Opens (or replaces) a helper session. At most two are kept.
pub async fn unit_viewer_helper_session_open(
    ctx: CommandContext,
    args: UnitViewerHelperSessionOpenArgs,
) -> Result<UnitViewerHelperSessionOpenResult, CommandError> {
    open_helper_session(&ctx.backend().shared.uv_helper_sessions, args, Vec::new())?;
    Ok(UnitViewerHelperSessionOpenResult { success: true })
}

/// Opens a helper session that remembers the mods its catalog was built for (`getUnitViewerCatalog`, T3c).
pub(crate) fn open_helper_session(
    sessions: &UvHelperSessions,
    args: UnitViewerHelperSessionOpenArgs,
    enabled_mods: Vec<crate::app::feature::ModArg>,
) -> Result<(), CommandError> {
    let game = PackGame::from_id(&args.game)
        .ok_or_else(|| CommandError::invalid_args(format!("Unknown game {}", args.game)))?;
    log::debug!(
        "Unit Viewer helper session {} opened over {} packs ({})",
        args.session_id,
        args.asset_pack_paths.len(),
        args.data_folder
    );
    sessions.insert(UvHelperSession {
        id: args.session_id,
        parent: None,
        game,
        asset_pack_paths: args.asset_pack_paths,
        vanilla_pack_names: args.vanilla_pack_names.iter().map(|name| lower(name)).collect(),
        vanilla_index: args.vanilla_pack_index,
        indexes: Mutex::default(),
        catalogs: Mutex::default(),
        reported: Mutex::default(),
        assets: Default::default(),
        animation_bundles: Default::default(),
        enabled_mods,
    });
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// unit_viewer_vmd_catalog

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerVmdCatalogArgs {
    pub session_id: String,
    #[serde(default)]
    #[specta(optional)]
    pub asset_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerVmdCatalogResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub catalog: Option<VariantMeshCatalog>,
}

/// `getUnitViewerVariantMeshCatalog`: no `.variantmeshdefinition` completion (unlike the Visuals catalog), memoised per
/// session by `normalize(assetPath).toLowerCase()`.
pub async fn unit_viewer_vmd_catalog(
    ctx: CommandContext,
    args: UnitViewerVmdCatalogArgs,
) -> Result<UnitViewerVmdCatalogResult, CommandError> {
    let fail =
        |error: &str| UnitViewerVmdCatalogResult { success: false, error: Some(error.to_string()), catalog: None };
    let Some(session) = session_of(&ctx, &args.session_id) else { return Ok(fail(EXPIRED)) };
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_cpu(move || {
            let normalized = normalize_pack_file_path(args.asset_path.as_deref().unwrap_or(""));
            if normalized.is_empty() {
                return fail(MISSING_PATH);
            }
            let key = lower(&normalized);
            let memo = lock(&session.catalogs).get(&key).cloned();
            let catalog = memo.unwrap_or_else(|| {
                let registry = &backend.shared.caches;
                let built = Arc::new(build_variant_mesh_catalog(&normalized, |definition_path| {
                    match session.read_text(registry, definition_path) {
                        Some(text) => ReadResult::Text(text),
                        None => ReadResult::Missing,
                    }
                }));
                lock(&session.catalogs).insert(key, built.clone());
                built
            });
            UnitViewerVmdCatalogResult { success: true, error: None, catalog: Some((*catalog).clone()) }
        })
        .await
}

// ---------------------------------------------------------------------------------------------------------------
// unit_viewer_bin_clips

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerBinClipsArgs {
    pub session_id: String,
    #[serde(default)]
    #[specta(optional)]
    pub table_name: Option<String>,
    /// `ground` (default when absent), `rider`, `flying` or `riderFlying`; anything else, `null` included, is invalid.
    #[serde(default, deserialize_with = "present")]
    #[specta(optional, type = specta_typescript::Unknown)]
    pub profile: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerBinClipsResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub clips: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub standing_clip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub standing_clip_metadata_path: Option<String>,
    /// `animations/database/battle/bin/<tableName>.bin`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub fragment_path: Option<String>,
    /// Every clip by slot; absent for a table whose layout cannot be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub entries: Option<Vec<BinAnimation>>,
}

fn bin_failure(error: &str) -> UnitViewerBinClipsResult {
    UnitViewerBinClipsResult {
        success: false,
        error: Some(error.to_string()),
        clips: None,
        standing_clip: None,
        standing_clip_metadata_path: None,
        fragment_path: None,
        entries: None,
    }
}

/// `getUnitViewerAnimationBinClips`. The checks run in the TypeScript's order: session, table name, the table (a bad
/// profile on a missing table answers "not found"), then the profile.
pub async fn unit_viewer_bin_clips(
    ctx: CommandContext,
    args: UnitViewerBinClipsArgs,
) -> Result<UnitViewerBinClipsResult, CommandError> {
    let Some(session) = session_of(&ctx, &args.session_id) else { return Ok(bin_failure(EXPIRED)) };
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_cpu(move || {
            let table_name = args.table_name.as_deref().unwrap_or("");
            if !is_table_name(table_name) {
                return bin_failure("Invalid animation table");
            }
            let Some(table) = session.animation_table(&backend.shared.caches, table_name) else {
                return bin_failure("Animation table not found");
            };
            let profile = match args.profile.as_ref() {
                None => Some(AnimationProfile::Ground),
                Some(serde_json::Value::String(name)) => AnimationProfile::from_name(name),
                Some(_) => None,
            };
            let Some(profile) = profile else { return bin_failure("Invalid animation profile") };
            let standing = pick_bin_standing_entry(&table, profile);
            UnitViewerBinClipsResult {
                success: true,
                error: None,
                clips: Some(extract_bin_anim_clip_paths(&table)),
                standing_clip: standing.as_ref().map(|entry| entry.clip.clone()),
                standing_clip_metadata_path: standing.and_then(|entry| entry.metadata_path),
                fragment_path: Some(format!("animations/database/battle/bin/{table_name}.bin")),
                entries: list_bin_animations(&table),
            }
        })
        .await
}

// ---------------------------------------------------------------------------------------------------------------
// unit_viewer_skeleton_anim

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerSkeletonAnimArgs {
    pub session_id: String,
    #[serde(default)]
    #[specta(optional)]
    pub asset_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerSkeletonAnimResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub bones: Option<Vec<TwAnimBone>>,
    /// The pack's own spelling of the file that was read (the fallback's when the tech fallback applied).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub resolved_path: Option<String>,
}

fn skeleton_failure(error: impl Into<String>) -> UnitViewerSkeletonAnimResult {
    UnitViewerSkeletonAnimResult { success: false, error: Some(error.into()), bones: None, resolved_path: None }
}

/// `getUnitViewerSkeletonAnim`: the animation's skeleton, with the single-sibling fallback inside a `\tech\` folder.
pub async fn unit_viewer_skeleton_anim(
    ctx: CommandContext,
    args: UnitViewerSkeletonAnimArgs,
) -> Result<UnitViewerSkeletonAnimResult, CommandError> {
    let Some(session) = session_of(&ctx, &args.session_id) else { return Ok(skeleton_failure(EXPIRED)) };
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_cpu(move || {
            let registry = &backend.shared.caches;
            let normalized = normalize_pack_file_path(args.asset_path.as_deref().unwrap_or(""));
            if !lower(&normalized).ends_with(".anim") {
                return skeleton_failure("Not an animation path");
            }
            let mut asset = session.read_asset(registry, &normalized);
            if asset.is_none() && is_tech_animation(&normalized) {
                let folder = &normalized[..normalized.rfind('\\').map_or(0, |at| at + 1)];
                let available = session.tech_folder_files(registry, folder);
                if let Some(fallback) = find_tech_animation_fallback(&normalized, available.iter().map(String::as_str))
                {
                    asset = session.read_asset(registry, &fallback);
                }
            }
            let Some(asset) = asset else { return skeleton_failure("Animation not found") };
            match parse_tw_anim_skeleton(&asset.bytes) {
                Ok(bones) => UnitViewerSkeletonAnimResult {
                    success: true,
                    error: None,
                    bones: Some(bones),
                    resolved_path: Some(asset.resolved_path),
                },
                Err(message) => skeleton_failure(message),
            }
        })
        .await
}

// ---------------------------------------------------------------------------------------------------------------
// unit_painter_faction_mask_bindings

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitPainterFactionMaskBindingsArgs {
    pub session_id: String,
    #[serde(default)]
    #[specta(optional)]
    pub asset_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitPainterMaskBinding {
    pub base_colour_source_path: String,
    pub base_colour_preview_file_names: [String; 2],
    /// As written in the material; the adapter builds `unitAssetUrl(sessionId, maskPath)`.
    pub mask_path: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitPainterFactionMaskBindingsResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub bindings: Option<Vec<UnitPainterMaskBinding>>,
}

fn is_reference_extension(extension: Option<SupportedExtension>) -> bool {
    matches!(
        extension,
        Some(SupportedExtension::VariantMeshDefinition | SupportedExtension::WsModel | SupportedExtension::XmlMaterial)
    )
}

/// `getUnitPainterFactionMaskBindings`: a breadth-first walk over the variant mesh definitions, models and materials
/// below the root; a material with both a faction base colour and a mask binds them once.
fn mask_bindings(session: &UvHelperSession, registry: &CacheRegistry, root_path: &str) -> Vec<UnitPainterMaskBinding> {
    let mut queue = std::collections::VecDeque::from([root_path.to_string()]);
    let mut seen: HashSet<String> = HashSet::new();
    let mut binding_keys: HashSet<String> = HashSet::new();
    let mut bindings = Vec::new();
    while let Some(requested_path) = queue.pop_front() {
        let key = normalize_pack_file_path_key(&requested_path);
        if key.is_empty() || !seen.insert(key) {
            continue;
        }
        let extension = get_supported_visual_dependency_extension(&requested_path);
        if !is_reference_extension(extension) {
            continue;
        }
        let Some(text) = session.read_text(registry, &requested_path).filter(|text| !text.is_empty()) else { continue };
        if extension == Some(SupportedExtension::XmlMaterial) {
            if let Some(textures) = get_visual_material_faction_textures(&text) {
                if let (Some(base), Some(mask)) = (
                    textures.base_colour_path.filter(|path| !path.is_empty()),
                    textures.mask_path.filter(|path| !path.is_empty()),
                ) {
                    let binding = faction_mask_binding(&base, &mask);
                    if binding_keys.insert(binding.binding_key.clone()) {
                        bindings.push(UnitPainterMaskBinding {
                            base_colour_source_path: binding.base_colour_source_path,
                            base_colour_preview_file_names: binding.base_colour_preview_file_names,
                            mask_path: binding.mask_path,
                        });
                    }
                }
            }
        }
        for reference in get_supported_visual_references(&text) {
            if is_reference_extension(get_supported_visual_dependency_extension(&reference)) {
                queue.push_back(reference);
            }
        }
    }
    bindings
}

/// `getUnitPainterFactionMaskBindings`.
pub async fn unit_painter_faction_mask_bindings(
    ctx: CommandContext,
    args: UnitPainterFactionMaskBindingsArgs,
) -> Result<UnitPainterFactionMaskBindingsResult, CommandError> {
    let fail = |error: &str| UnitPainterFactionMaskBindingsResult {
        success: false,
        error: Some(error.to_string()),
        bindings: None,
    };
    let Some(session) = session_of(&ctx, &args.session_id) else { return Ok(fail(EXPIRED)) };
    let backend: Backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_cpu(move || {
            let root = normalize_pack_file_path(args.asset_path.as_deref().unwrap_or(""));
            if root.is_empty() {
                return fail(MISSING_PATH);
            }
            let bindings = mask_bindings(&session, &backend.shared.caches, &root);
            UnitPainterFactionMaskBindingsResult { success: true, error: None, bindings: Some(bindings) }
        })
        .await
}

#[cfg(any(test, feature = "test-harness"))]
pub(super) fn commands() -> Vec<Command> {
    collect_commands![
        unit_viewer_helper_session_open,
        unit_viewer_vmd_catalog,
        unit_viewer_bin_clips,
        unit_viewer_skeleton_anim,
        unit_painter_faction_mask_bindings
    ]
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::{json, Value};

    use super::super::tests::{pack_bytes, Dir};
    use super::*;
    use crate::{Backend, NullSink};

    fn backend() -> Backend {
        Backend::new("t", Arc::new(NullSink))
    }

    async fn call(b: &Backend, name: &str, args: Value) -> Value {
        serde_json::from_str(&b.call(name, &args.to_string(), None).await.unwrap()).unwrap()
    }

    const BIN: &str = "animations\\database\\battle\\bin\\t.bin";

    /// A version 4 bin with one entry (slot 1, `clip`).
    fn bin(clip: &str) -> Vec<u8> {
        let string = |s: &str| [&(s.len() as u16).to_le_bytes()[..], s.as_bytes()].concat();
        let mut out = Vec::new();
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&3u32.to_le_bytes());
        for name in ["n", "", "", "h", ""] {
            out.extend(string(name));
        }
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&[0u8; 13]);
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend(string(clip));
        out.extend(string(""));
        out.extend(string(""));
        out
    }

    fn write_pack(dir: &Dir, name: &str, entries: &[(&str, &[u8])]) -> String {
        let path = dir.path(name);
        std::fs::write(&path, pack_bytes(entries)).unwrap();
        path
    }

    async fn open(b: &Backend, packs: &[String], names: &[&str], index: Value) {
        let args = json!({
            "sessionId": "uv", "game": "wh3", "assetPackPaths": packs, "vanillaPackNames": names,
            "dataFolder": "d", "vanillaPackIndex": index,
        });
        assert_eq!(call(b, "unit_viewer_helper_session_open", args).await["success"], true);
    }

    #[test]
    fn candidates_are_the_path_then_the_image_extensions() {
        assert_eq!(asset_candidates("a\\b.png"), ["a\\b.png", "a\\b.webp", "a\\b.jpg"]);
        assert_eq!(asset_candidates("a\\b.webp"), ["a\\b.webp", "a\\b.png", "a\\b.jpg"]);
        assert_eq!(asset_candidates("a\\b.jpg"), ["a\\b.jpg", "a\\b.png", "a\\b.webp"]);
        assert_eq!(asset_candidates("a\\b.JPEG"), ["a\\b.JPEG", "a\\b.png", "a\\b.webp", "a\\b.jpg"]);
        assert_eq!(
            asset_candidates("a\\b.xml.material"),
            ["a\\b.xml.material", "a\\b.xml.material.png", "a\\b.xml.material.webp", "a\\b.xml.material.jpg"]
        );
        assert_eq!(asset_candidates("a\\b"), ["a\\b", "a\\b.png", "a\\b.webp", "a\\b.jpg"]);
        // only a trailing image extension is removed
        assert_eq!(asset_candidates("a.png\\b.dds")[1], "a.png\\b.dds.png");
    }

    #[test]
    fn tech_paths_and_table_names_follow_the_typescript_patterns() {
        assert!(is_tech_animation("variantmeshes\\wh_variantmodels\\wm\\tech\\x.anim"));
        assert!(is_tech_animation("A\\TECH\\X.ANIM"));
        assert!(!is_tech_animation("a\\techx\\x.anim"));
        assert!(!is_tech_animation("a\\tech\\.anim"));
        assert!(!is_tech_animation("a\\tech\\sub\\x.anim"));
        assert!(!is_tech_animation("tech\\x.anim"));
        for ok in ["a", "A_b-1.x", "wm.hu"] {
            assert!(is_table_name(ok), "{ok}");
        }
        for bad in ["", "a b", "a/b", "a\\b", "é"] {
            assert!(!is_table_name(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn the_walk_is_reversed_so_the_first_sorted_mod_wins_and_mods_beat_vanilla() {
        let dir = Dir::new("uv-order");
        let item = "a\\t.xml";
        let vanilla = write_pack(&dir, "data.pack", &[(item, b"vanilla")]);
        let variants = write_pack(&dir, "variants.pack", &[(item, b"variants")]);
        let mod_b = write_pack(&dir, "b.pack", &[(item, b"mod b")]);
        let mod_a = write_pack(&dir, "!!a.pack", &[(item, b"mod a")]);
        let b = backend();
        // today's list: the vanilla packs in manifest order, then the mods reversed (last sorted first)
        open(&b, &[vanilla, variants, mod_b, mod_a], &["data.pack", "variants.pack"], Value::Null).await;
        let session = b.shared.uv_helper_sessions.get("uv").unwrap();
        let asset = session.read_asset(&b.shared.caches, item).unwrap();
        assert_eq!(asset.bytes, b"mod a");
        let reversed = session.narrowed_pack_paths(&b.shared.caches, &["x".to_string()]);
        let names: Vec<&str> = reversed.iter().map(|p| base_name(p)).collect();
        assert_eq!(names, ["!!a.pack", "b.pack", "variants.pack", "data.pack"]);
    }

    #[tokio::test]
    async fn within_a_pack_the_candidates_are_tried_in_order_and_the_first_pack_with_any_wins() {
        let dir = Dir::new("uv-candidates");
        let high = write_pack(&dir, "high.pack", &[("i\\x.webp", b"webp in the first pack")]);
        let low = write_pack(
            &dir,
            "low.pack",
            &[("i\\x.png", b"png in the second pack"), ("i\\y.png", b"y png"), ("i\\y.webp", b"y webp")],
        );
        let b = backend();
        open(&b, &[low, high], &[], Value::Null).await;
        let session = b.shared.uv_helpers_for_test();
        let first = session.read_asset(&b.shared.caches, "I\\X.PNG").unwrap();
        assert_eq!(
            (first.bytes.as_slice(), first.resolved_path.as_str()),
            (&b"webp in the first pack"[..], "i\\x.webp")
        );
        // in one pack the path itself comes before the other extensions
        let both = session.read_asset(&b.shared.caches, "i\\y.webp").unwrap();
        assert_eq!(both.bytes, b"y webp");
        assert_eq!(session.read_asset(&b.shared.caches, "i\\y.png").unwrap().bytes, b"y png");
        assert!(session.read_asset(&b.shared.caches, "i\\none.png").is_none());
    }

    #[tokio::test]
    async fn unreadable_packs_are_skipped() {
        let dir = Dir::new("uv-unreadable");
        let broken = dir.path("broken.pack");
        std::fs::write(&broken, b"PFH5 this is not a pack").unwrap();
        let good = write_pack(&dir, "good.pack", &[(BIN, &bin("a\\x.anim"))]);
        let missing = dir.path("missing.pack");
        let b = backend();
        open(&b, &[good, broken, missing], &[], Value::Null).await;
        let answer = call(&b, "unit_viewer_bin_clips", json!({"sessionId": "uv", "tableName": "t"})).await;
        assert_eq!(answer["success"], true, "{answer}");
        assert_eq!(answer["clips"], json!(["a\\x.anim"]));
    }

    #[tokio::test]
    async fn the_bin_checks_run_in_the_typescript_order() {
        let dir = Dir::new("uv-bin");
        let pack = write_pack(&dir, "m.pack", &[(BIN, &bin("a\\Stand.anim"))]);
        let b = backend();
        open(&b, &[pack], &[], Value::Null).await;
        let call_bin = |table: Value, profile: Option<Value>| {
            let mut args = json!({"sessionId": "uv"});
            if !table.is_null() {
                args["tableName"] = table;
            }
            if let Some(profile) = profile {
                args["profile"] = profile;
            }
            call(&b, "unit_viewer_bin_clips", args)
        };
        let error = |answer: Value| answer["error"].as_str().unwrap().to_string();
        // the session, then the table name, then the table, then the profile
        assert_eq!(
            call(&b, "unit_viewer_bin_clips", json!({"sessionId": "gone", "tableName": "!", "profile": "x"})).await
                ["error"],
            "Unit Viewer session expired"
        );
        assert_eq!(error(call_bin(json!("a/b"), Some(json!("bogus"))).await), "Invalid animation table");
        assert_eq!(error(call_bin(Value::Null, None).await), "Invalid animation table");
        // a bad profile on a table that is not there is "not found"
        assert_eq!(error(call_bin(json!("zz"), Some(json!("bogus"))).await), "Animation table not found");
        assert_eq!(error(call_bin(json!("t"), Some(json!("bogus"))).await), "Invalid animation profile");
        // `null` is not the default (only an absent profile is)
        assert_eq!(error(call_bin(json!("t"), Some(Value::Null)).await), "Invalid animation profile");
        assert_eq!(error(call_bin(json!("t"), Some(json!(3))).await), "Invalid animation profile");
        for profile in
            [None, Some(json!("ground")), Some(json!("rider")), Some(json!("flying")), Some(json!("riderFlying"))]
        {
            let answer = call_bin(json!("t"), profile).await;
            assert_eq!(answer["success"], true, "{answer}");
            assert_eq!(answer["fragmentPath"], "animations/database/battle/bin/t.bin");
            assert_eq!(answer["standingClip"], "a\\stand.anim");
        }
        // the table name keeps its spelling in the path; the lookup is case-insensitive
        let answer = call_bin(json!("T"), None).await;
        assert_eq!(answer["fragmentPath"], "animations/database/battle/bin/T.bin");
    }

    #[tokio::test]
    async fn tables_come_from_mod_bundles_then_loose_files_then_vanilla_bundles() {
        let dir = Dir::new("uv-animpack");
        let bundle = |files: &[(&str, &[u8])]| {
            let mut out = (files.len() as u32).to_le_bytes().to_vec();
            for (name, bytes) in files {
                out.extend_from_slice(&(name.len() as u16).to_le_bytes());
                out.extend_from_slice(name.as_bytes());
                out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                out.extend_from_slice(bytes);
            }
            out
        };
        let table = |name: &str| format!("animations/database/battle/bin/{name}.bin");
        let folder = "animations\\database\\battle\\bin\\";
        let loose = |name: &str| format!("{folder}{name}.bin");
        let vanilla_bundle = bundle(&[
            (&table("only_bundled"), &bin("v\\bundled.anim")),
            (&table("both"), &bin("v\\bundled.anim")),
            (&table("modded"), &bin("v\\bundled.anim")),
        ]);
        let vanilla = write_pack(
            &dir,
            "data.pack",
            &[
                (&format!("{folder}tables.animpack"), &vanilla_bundle),
                (&loose("both"), &bin("v\\loose.anim")),
                (&loose("modded"), &bin("v\\loose.anim")),
            ],
        );
        let high = bundle(&[(&table("Modded"), &bin("high\\mod.anim"))]);
        let low = bundle(&[(&table("modded"), &bin("low\\mod.anim")), (&table("low"), &bin("low\\mod.anim"))]);
        let low = write_pack(&dir, "low.pack", &[("animations\\low.animpack", &low)]);
        let broken = write_pack(&dir, "broken.pack", &[("animations\\broken.animpack", b"\xff\xff\xff\xff")]);
        let high = write_pack(&dir, "high.pack", &[("animations\\high.animpack", &high)]);
        let b = backend();
        open(&b, &[vanilla, low, broken, high], &["data.pack"], Value::Null).await;
        for (name, clip) in [
            ("modded", "high\\mod.anim"),
            ("low", "low\\mod.anim"),
            ("both", "v\\loose.anim"),
            ("only_bundled", "v\\bundled.anim"),
            // a second ask is answered from what was kept
            ("only_bundled", "v\\bundled.anim"),
        ] {
            let answer = call(&b, "unit_viewer_bin_clips", json!({"sessionId": "uv", "tableName": name})).await;
            assert_eq!(answer["standingClip"], clip, "{name}: {answer}");
            assert_eq!(answer["entries"], json!([{"slot": "STAND", "category": "idle", "path": clip}]), "{name}");
        }
        let answer = call(&b, "unit_viewer_bin_clips", json!({"sessionId": "uv", "tableName": "none"})).await;
        assert_eq!(answer["error"], "Animation table not found");
    }

    /// A game data folder with packs, a manifest and a vanilla pack index built from them.
    /// A pack to write: its name and its entries.
    type PackSpec<'a> = (&'a str, &'a [(&'a str, &'a [u8])]);

    async fn indexed(dir: &Dir, packs: &[PackSpec<'_>], b: &Backend) -> (Vec<String>, Value) {
        std::fs::write(dir.path("manifest.txt"), "manifest").unwrap();
        let paths: Vec<String> = packs.iter().map(|(name, entries)| write_pack(dir, name, entries)).collect();
        let names: Vec<&str> = packs.iter().map(|(name, _)| *name).collect();
        let ensured = call(
            b,
            "vanilla_pack_index_ensure",
            json!({"game": "wh3", "dataFolder": dir.path(""), "packNames": names, "userDataPath": dir.path("ud"), "generation": 1}),
        )
        .await;
        assert!(ensured["path"].is_string(), "{ensured}");
        (paths, json!({"identity": ensured["identity"], "path": ensured["path"]}))
    }

    #[tokio::test]
    async fn a_confirmed_vanilla_index_narrows_the_walk_to_the_winning_pack() {
        let dir = Dir::new("uv-narrow");
        let b = backend();
        let (paths, index) = indexed(
            &dir,
            &[
                ("data.pack", &[("a\\one.xml", b"d1"), ("a\\two.xml", b"d2")]),
                ("variants.pack", &[("a\\one.xml", b"v1")]),
                ("terrain.pack", &[("a\\terr.xml", b"t")]),
            ],
            &b,
        )
        .await;
        let modpack = write_pack(&dir, "m.pack", &[("a\\m.xml", b"m")]);
        let names = ["data.pack", "variants.pack", "terrain.pack"];
        // the session leaves terrain.pack out, as `getUnitViewerAssetPackPaths` does
        let session_list = vec![paths[0].clone(), paths[1].clone(), modpack.clone()];
        open(&b, &session_list, &names, index).await;
        let session = b.shared.uv_helpers_for_test();
        let narrowed = |files: &[&str]| -> Vec<String> {
            let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
            session.narrowed_pack_paths(&b.shared.caches, &files).iter().map(|p| base_name(p).to_string()).collect()
        };
        // the mods stay, and only the vanilla pack that wins the path
        assert_eq!(narrowed(&["a\\one.xml"]), ["m.pack", "variants.pack"]);
        assert_eq!(narrowed(&["a\\two.xml"]), ["m.pack", "data.pack"]);
        assert_eq!(narrowed(&["a\\one.xml", "a\\two.xml"]), ["m.pack", "variants.pack", "data.pack"]);
        // a path no vanilla pack holds: the mods alone
        assert_eq!(narrowed(&["a\\nothing.xml"]), ["m.pack"]);
        // the winning pack is one the session does not hold: the whole list, as the index cannot say more
        assert_eq!(narrowed(&["a\\terr.xml"]), ["m.pack", "variants.pack", "data.pack"]);
        // every candidate spelling counts
        assert_eq!(narrowed(&["a\\two.png"]), ["m.pack"]);
        // without an index nothing is narrowed
        open(&b, &session_list, &names, Value::Null).await;
        let session = b.shared.uv_helpers_for_test();
        assert_eq!(session.narrowed_pack_paths(&b.shared.caches, &["a\\one.xml".to_string()]).len(), 3);
        // an index that does not hold the identity it was given is not confirmed: the whole list again
        let (_, other) = indexed(&Dir::new("uv-narrow-other"), &[("data.pack", &[("a\\x.xml", b"x")])], &b).await;
        let mut wrong = other.clone();
        wrong["identity"]["packCount"] = json!(99);
        open(&b, &session_list, &names, wrong).await;
        let session = b.shared.uv_helpers_for_test();
        assert_eq!(session.narrowed_pack_paths(&b.shared.caches, &["a\\one.xml".to_string()]).len(), 3);
    }

    #[tokio::test]
    async fn the_tech_fallback_takes_the_single_sibling_from_the_index_and_from_mods() {
        let dir = Dir::new("uv-tech");
        let b = backend();
        // the file contents are never parsed here: the tests look at which file the fallback reads
        let sk: &[u8] = b"skeleton";
        let (paths, index) = indexed(
            &dir,
            &[
                ("data.pack", &[("v\\w\\tech\\only.anim", sk), ("v\\x\\tech\\a.anim", sk), ("v\\x\\tech\\b.anim", sk)]),
                ("variants.pack", &[("v\\y\\tech\\c.anim", sk)]),
            ],
            &b,
        )
        .await;
        let modpack = write_pack(&dir, "m.pack", &[("V\\Z\\Tech\\Mod.anim", sk)]);
        let list = vec![paths[0].clone(), paths[1].clone(), modpack];
        let names = ["data.pack", "variants.pack"];
        for index in [index, Value::Null] {
            let indexed = !index.is_null();
            open(&b, &list, &names, index).await;
            let session = b.shared.uv_helpers_for_test();
            // what the handler reads for a requested tech path that is not in the packs
            let target = |requested: &str| -> Option<String> {
                let folder = &requested[..requested.rfind('\\').unwrap() + 1];
                let available = session.tech_folder_files(&b.shared.caches, folder);
                let fallback = find_tech_animation_fallback(requested, available.iter().map(String::as_str))?;
                session.read_asset(&b.shared.caches, &fallback).map(|asset| asset.resolved_path)
            };
            // one sibling in vanilla: read under the pack's own spelling
            assert_eq!(
                target("v\\w\\tech\\wanted.anim").as_deref(),
                Some("v\\w\\tech\\only.anim"),
                "indexed {indexed}"
            );
            // two siblings: ambiguous
            assert_eq!(target("v\\x\\tech\\wanted.anim"), None, "indexed {indexed}");
            // one sibling in another vanilla pack of the session
            assert_eq!(target("v\\y\\tech\\wanted.anim").as_deref(), Some("v\\y\\tech\\c.anim"), "indexed {indexed}");
            // the only sibling is in a mod, spelled with capitals
            assert_eq!(target("v\\z\\tech\\wanted.anim").as_deref(), Some("V\\Z\\Tech\\Mod.anim"), "indexed {indexed}");
            // through the command: found means the file is read (here it fails to parse), not found is "not found"
            let skel =
                |path: &str| call(&b, "unit_viewer_skeleton_anim", json!({"sessionId": "uv", "assetPath": path}));
            assert_ne!(skel("v\\w\\tech\\wanted.anim").await["error"], "Animation not found", "indexed {indexed}");
            assert_eq!(skel("v\\x\\tech\\wanted.anim").await["error"], "Animation not found");
            assert_eq!(skel("v\\w\\other\\wanted.anim").await["error"], "Animation not found");
            assert_eq!(skel("v\\w\\tech\\wanted.txt").await["error"], "Not an animation path");
        }
    }

    #[tokio::test]
    async fn side_sessions_do_not_evict_their_parent_and_go_with_it() {
        let sessions = UvHelperSessions::default();
        let open = |id: &str| {
            let args = serde_json::from_value(json!({
                "sessionId": id, "game": "wh3", "assetPackPaths": [], "vanillaPackNames": [], "dataFolder": ""
            }))
            .unwrap();
            open_helper_session(&sessions, args, Vec::new()).unwrap();
        };
        open("a");
        open("b");
        assert!(sessions.open_child("a", "a-vanilla", vec!["v.pack".into()], Vec::new()));
        assert!(sessions.open_child("a", "a-final", vec!["m.pack".into()], Vec::new()));
        assert!(sessions.open_child("a", "a-final", Vec::new(), Vec::new()));
        assert_eq!(sessions.ids(), ["a", "b", "a-vanilla", "a-final"]);
        assert_eq!(sessions.get("a-final").unwrap().asset_pack_paths, ["m.pack"]);
        open("c");
        assert_eq!(sessions.ids(), ["b", "c"]);
        assert!(!sessions.open_child("a", "a-vanilla", Vec::new(), Vec::new()));
    }

    #[tokio::test]
    async fn helper_sessions_are_capped_at_two_evict_the_oldest_created_and_are_cleared_by_reset() {
        let b = backend();
        let open_id = |id: &'static str| {
            let args =
                json!({"sessionId": id, "game": "wh3", "assetPackPaths": [], "vanillaPackNames": [], "dataFolder": ""});
            let b = b.clone();
            async move { call(&b, "unit_viewer_helper_session_open", args).await }
        };
        for id in ["u1", "u2"] {
            assert_eq!(open_id(id).await["success"], true);
        }
        assert_eq!(b.shared.uv_helper_sessions.ids(), ["u1", "u2"]);
        // a lookup is not a use: touching u1 does not save it when u3 comes
        let bin = |id: &str| call(&b, "unit_viewer_bin_clips", json!({"sessionId": id, "tableName": "t"}));
        assert_eq!(bin("u1").await["error"], "Animation table not found");
        open_id("u3").await;
        assert_eq!(b.shared.uv_helper_sessions.ids(), ["u2", "u3"]);
        assert_eq!(bin("u1").await["error"], "Unit Viewer session expired");
        // the same id is a new session: it goes last
        open_id("u2").await;
        assert_eq!(b.shared.uv_helper_sessions.ids(), ["u3", "u2"]);
        assert_eq!(call(&b, "visuals_reset", json!({})).await["success"], true);
        assert!(b.shared.uv_helper_sessions.ids().is_empty());
        open_id("u1").await;
        b.release_memory();
        assert!(b.shared.uv_helper_sessions.ids().is_empty());
        let unknown =
            json!({"sessionId": "x", "game": "nope", "assetPackPaths": [], "vanillaPackNames": [], "dataFolder": ""});
        assert!(b.call("unit_viewer_helper_session_open", &unknown.to_string(), None).await.is_err());
    }

    #[tokio::test]
    async fn the_mask_walk_binds_each_pair_once_and_follows_only_supported_references() {
        let dir = Dir::new("uv-masks");
        let material = |base: &str, mask: &str| {
            format!(
                "<material><textures><texture><slot>t_xml_base_colour</slot><source>{base}</source></texture>\
                 <texture><slot>t_xml_mask</slot><source>{mask}</source></texture></textures></material>"
            )
        };
        let vmd = "<VARIANT_MESH><SLOT name='a'><VARIANT_MESH model='m\\one.wsmodel'/><VARIANT_MESH model='m\\two.wsmodel'/>\
                   <VARIANT_MESH model='m\\skip.rigid_model_v2'/><VARIANT_MESH_REFERENCE definition='v\\loop.variantmeshdefinition'/></SLOT></VARIANT_MESH>";
        let one = "<model><material>m\\same.xml.material</material><material>m\\other.xml.material</material></model>";
        let two = "<model><material>M\\SAME.xml.material</material></model>";
        let same = material("t\\Base.dds", "t\\Mask.dds");
        let other = material("t\\Base2.dds", "t\\Mask2.dds");
        let loop_vmd =
            "<VARIANT_MESH><VARIANT_MESH_REFERENCE definition='v\\root.variantmeshdefinition'/></VARIANT_MESH>";
        let pack = write_pack(
            &dir,
            "m.pack",
            &[
                ("v\\root.variantmeshdefinition", vmd.as_bytes()),
                ("v\\loop.variantmeshdefinition", loop_vmd.as_bytes()),
                ("m\\one.wsmodel", one.as_bytes()),
                ("m\\two.wsmodel", two.as_bytes()),
                ("m\\same.xml.material", same.as_bytes()),
                ("m\\other.xml.material", other.as_bytes()),
            ],
        );
        let b = backend();
        open(&b, &[pack], &[], Value::Null).await;
        let answer = call(
            &b,
            "unit_painter_faction_mask_bindings",
            json!({"sessionId": "uv", "assetPath": "V/Root.variantmeshdefinition"}),
        )
        .await;
        assert_eq!(answer["success"], true, "{answer}");
        let bindings = answer["bindings"].as_array().unwrap();
        assert_eq!(bindings.len(), 2, "{answer}");
        assert_eq!(bindings[0]["baseColourSourcePath"], "t\\Base.dds");
        assert_eq!(bindings[0]["maskPath"], "t\\Mask.dds");
        assert_eq!(bindings[1]["baseColourSourcePath"], "t\\Base2.dds");
        assert!(bindings[0]["baseColourPreviewFileNames"][1] == "Base.ktx2");
        assert_eq!(
            call(&b, "unit_painter_faction_mask_bindings", json!({"sessionId": "uv", "assetPath": ""})).await["error"],
            "Missing variantmeshdefinition path"
        );
    }
}
