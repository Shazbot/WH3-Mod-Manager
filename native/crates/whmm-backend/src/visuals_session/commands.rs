//! The Visuals session commands (S17-1b). All are main-only (the adapter in Electron main calls them; none is in the
//! renderer allow-list `RENDERER_COMMANDS`). Domain failures are result objects `{ success: false, error }` with the strings the
//! TypeScript handlers used; only invalid argument types are backend errors. Results cross as JSON text like every
//! command, and the preload parses the large ones.
use serde::{Deserialize, Serialize};
use specta_typescript::Unknown;
use whmm_core::js::lower;
use whmm_core::pack::PackGame;
use whmm_features::visuals::files::{decode_packed_file_text, search_files};
use whmm_features::visuals::normalize_pack_file_path;
use whmm_features::visuals::variant_mesh::{build_variant_mesh_catalog, ReadResult, VariantMeshCatalog};

use super::VisualsSession;
use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;

const EXPIRED: &str = "Visuals session expired or missing";
const MISSING_PATH: &str = "Missing variantmeshdefinition path";

fn session_of(ctx: &CommandContext, session_id: &str) -> Option<std::sync::Arc<VisualsSession>> {
    ctx.backend().shared.visuals_sessions.get(session_id)
}

// ---------------------------------------------------------------------------------------------------------------
// visuals_session_open

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsSessionOpenArgs {
    /// `visuals_` + the object-hash of game, language and the sorted enabled mod paths; computed by the adapter.
    pub session_id: String,
    /// Game id (`wh3`, `wh2`, ...); every pack of the session is opened with it.
    pub game: String,
    /// Low to high priority: `variants*.pack` in collator order, then `data.pack`; only the files that exist.
    pub vanilla_pack_paths: Vec<String>,
    /// In `sortByNameAndLoadOrder` order (the first one wins).
    pub mod_pack_paths: Vec<String>,
    /// `userData/visuals/files-cache-<game>.bin`.
    pub cache_path: String,
    /// Stored in the cache header; a cache of another app version is ignored.
    pub app_version: String,
    /// Also answer whether every pack has a current cache entry, setting the file list from it when so.
    #[serde(default)]
    #[specta(optional)]
    pub prefill: Option<bool>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsSessionOpenResult {
    pub success: bool,
    /// With `prefill`: every pack had a current cache entry, so the file list is ready.
    pub prefilled: bool,
}

/// Opens (or replaces) a session. The file list is not built here unless `prefill` finds it complete in the cache.
#[specta::specta]
pub async fn visuals_session_open(
    ctx: CommandContext,
    args: VisualsSessionOpenArgs,
) -> Result<VisualsSessionOpenResult, CommandError> {
    let game = PackGame::from_id(&args.game)
        .ok_or_else(|| CommandError::invalid_args(format!("Unknown game {}", args.game)))?;
    // A session replaced under the same id must not answer from the old one's previews.
    ctx.backend().shared.visuals_dds.drop_session(&args.session_id);
    let session = ctx.backend().shared.visuals_sessions.insert(VisualsSession::new(
        args.session_id,
        game,
        args.vanilla_pack_paths,
        args.mod_pack_paths,
        args.cache_path,
        args.app_version,
    ));
    let prefilled = if args.prefill == Some(true) { session.prefill(ctx.backend()).await? } else { false };
    Ok(VisualsSessionOpenResult { success: true, prefilled })
}

// ---------------------------------------------------------------------------------------------------------------
// visuals_reset

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Default, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsResetArgs {}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsResetResult {
    pub success: bool,
}

#[cfg(any(test, feature = "test-harness"))]
/// Drops every session and pack index, the hover previews and the Unit Viewer helper sessions (a game switch).
#[specta::specta]
pub async fn visuals_reset(ctx: CommandContext, _args: VisualsResetArgs) -> Result<VisualsResetResult, CommandError> {
    let shared = &ctx.backend().shared;
    shared.visuals_sessions.clear();
    shared.visuals_dds.clear();
    shared.uv_helper_sessions.clear();
    Ok(VisualsResetResult { success: true })
}

// ---------------------------------------------------------------------------------------------------------------
// visuals_session_diagnostics

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsSessionDiagnosticsArgs {
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsSessionDiagnosticsResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
    /// One line per pack the session skipped (D-UNREADABLE), for the adapter to log.
    pub diagnostics: Vec<String>,
}

/// The packs the session skipped so far.
#[specta::specta]
pub async fn visuals_session_diagnostics(
    ctx: CommandContext,
    args: VisualsSessionDiagnosticsArgs,
) -> Result<VisualsSessionDiagnosticsResult, CommandError> {
    Ok(match session_of(&ctx, &args.session_id) {
        Some(session) => {
            VisualsSessionDiagnosticsResult { success: true, error: None, diagnostics: session.diagnostics() }
        }
        None => {
            VisualsSessionDiagnosticsResult { success: false, error: Some(EXPIRED.into()), diagnostics: Vec::new() }
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------
// visuals_search

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsSearchArgs {
    pub session_id: String,
    /// Absent or null searches everything.
    #[serde(default)]
    #[specta(optional)]
    pub query: Option<String>,
    /// Any JSON value, read like the handler's JavaScript did: `NaN` arrives as null, numeric strings work, 0 or
    /// null mean 0.
    #[serde(default)]
    #[specta(optional, type = Unknown)]
    pub offset: Option<serde_json::Value>,
    /// Like `offset`; 0, null and `NaN` mean 1000, the page is at most 1000 and at least 1.
    #[serde(default)]
    #[specta(optional, type = Unknown)]
    pub limit: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsFileResult {
    pub path: String,
    pub ext: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsSearchResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
    /// Matches before paging.
    #[specta(type = f64)]
    pub total: usize,
    pub results: Vec<VisualsFileResult>,
}

/// `searchVisualsFiles`: a case-insensitive substring search over the merged file list, paged.
#[specta::specta]
pub async fn visuals_search(ctx: CommandContext, args: VisualsSearchArgs) -> Result<VisualsSearchResult, CommandError> {
    let Some(session) = session_of(&ctx, &args.session_id) else {
        return Ok(VisualsSearchResult { success: false, error: Some(EXPIRED.into()), total: 0, results: Vec::new() });
    };
    let files = session.files(ctx.backend()).await?;
    ctx.backend()
        .spawn_cpu(move || {
            let (total, page) =
                search_files(&files, args.query.as_deref().unwrap_or(""), args.offset.as_ref(), args.limit.as_ref());
            VisualsSearchResult {
                success: true,
                error: None,
                total,
                results: page
                    .into_iter()
                    .map(|file| VisualsFileResult { path: file.path.clone(), ext: file.ext.to_string() })
                    .collect(),
            }
        })
        .await
}

// ---------------------------------------------------------------------------------------------------------------
// visuals_resolve

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsResolveArgs {
    pub session_id: String,
    pub file_name: String,
    /// Complete a name without a real extension to `variantmeshes\variantmeshdefinitions\<name>.variantmeshdefinition`.
    #[serde(default)]
    #[specta(optional)]
    pub variant_mesh_definition_fallback: Option<bool>,
    /// Tried first when it is exactly one of the session's pack paths.
    #[serde(default)]
    #[specta(optional)]
    pub preferred_pack_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsResolveResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
    /// The normalized (and completed) path; empty when the name is empty after normalizing.
    pub requested_path: String,
    /// Absent when no pack holds the file.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub pack_path: Option<String>,
    /// The pack's own spelling.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub file_name: Option<String>,
}

/// `resolveVisualsFileInSession`: which pack holds a file (mods in sorted order, then `data.pack`, then the
/// `variants*.pack` files from the last down; a preferred pack first).
#[specta::specta]
pub async fn visuals_resolve(
    ctx: CommandContext,
    args: VisualsResolveArgs,
) -> Result<VisualsResolveResult, CommandError> {
    let Some(session) = session_of(&ctx, &args.session_id) else {
        return Ok(VisualsResolveResult {
            success: false,
            error: Some(EXPIRED.into()),
            requested_path: String::new(),
            pack_path: None,
            file_name: None,
        });
    };
    ctx.backend()
        .spawn_cpu(move || {
            let resolved = session.resolve(
                &args.file_name,
                args.variant_mesh_definition_fallback == Some(true),
                args.preferred_pack_path.as_deref(),
            );
            let (pack_path, file_name) = match resolved.found {
                Some(found) => (Some(found.pack_path), Some(found.file_name)),
                None => (None, None),
            };
            VisualsResolveResult {
                success: true,
                error: None,
                requested_path: resolved.requested_path,
                pack_path,
                file_name,
            }
        })
        .await
}

// ---------------------------------------------------------------------------------------------------------------
// visuals_read_vmd

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsReadVmdArgs {
    pub session_id: String,
    pub file_name: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsResolvedFile {
    pub pack_path: String,
    pub file_name: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsReadVmdResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub resolved: Option<VisualsResolvedFile>,
}

/// `readVariantMeshDefinition`: resolves with the `.variantmeshdefinition` completion and returns the file as text
/// (`FF FE` UTF-16LE, a UTF-8 BOM stripped, anything else UTF-8).
#[specta::specta]
pub async fn visuals_read_vmd(
    ctx: CommandContext,
    args: VisualsReadVmdArgs,
) -> Result<VisualsReadVmdResult, CommandError> {
    let fail = |error: String| VisualsReadVmdResult { success: false, error: Some(error), text: None, resolved: None };
    let Some(session) = session_of(&ctx, &args.session_id) else { return Ok(fail(EXPIRED.into())) };
    ctx.backend()
        .spawn_cpu(move || {
            let resolved = session.resolve(&args.file_name, true, None);
            if resolved.requested_path.is_empty() {
                return fail(MISSING_PATH.into());
            }
            let Some(found) = resolved.found else {
                return fail(format!(
                    "File not found in enabled mods or vanilla visuals packs (variants*.pack/data.pack): {}",
                    resolved.requested_path
                ));
            };
            match session.read_found(&found) {
                Ok(bytes) => VisualsReadVmdResult {
                    success: true,
                    error: None,
                    text: Some(decode_packed_file_text(&bytes)),
                    resolved: Some(VisualsResolvedFile { pack_path: found.pack_path, file_name: found.file_name }),
                },
                Err(message) => {
                    session.record(&found.pack_path, &format!("cannot read {}: {message}", found.file_name));
                    fail(format!("Unable to decode {}", found.file_name))
                }
            }
        })
        .await
}

// ---------------------------------------------------------------------------------------------------------------
// visuals_vmd_catalog

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsVmdCatalogArgs {
    pub session_id: String,
    pub asset_path: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsVmdCatalogResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub catalog: Option<VariantMeshCatalog>,
}

/// `getVisualsVariantMeshCatalog`: the appearance catalog of a variantmeshdefinition over the session's packs
/// (extension completion on, no preferred pack), memoised per session by `normalize(assetPath).toLowerCase()`.
#[specta::specta]
pub async fn visuals_vmd_catalog(
    ctx: CommandContext,
    args: VisualsVmdCatalogArgs,
) -> Result<VisualsVmdCatalogResult, CommandError> {
    let fail = |error: String| VisualsVmdCatalogResult { success: false, error: Some(error), catalog: None };
    let Some(session) = session_of(&ctx, &args.session_id) else { return Ok(fail(EXPIRED.into())) };
    ctx.backend()
        .spawn_cpu(move || {
            let normalized = normalize_pack_file_path(&args.asset_path);
            if normalized.is_empty() {
                return fail(MISSING_PATH.into());
            }
            let key = lower(&normalized);
            if let Some(catalog) = session.catalog(&key) {
                return VisualsVmdCatalogResult { success: true, error: None, catalog: Some((*catalog).clone()) };
            }
            // The builder cannot fail: a read problem becomes a diagnostic, so there is no failed build to evict.
            let catalog = build_variant_mesh_catalog(&normalized, |definition_path| {
                let resolved = session.resolve(definition_path, true, None);
                let Some(found) = resolved.found else { return ReadResult::Missing };
                match session.read_found(&found) {
                    Ok(bytes) => ReadResult::Text(decode_packed_file_text(&bytes)),
                    // like the handler: a read that fails leaves no buffer, which reads as "not found"
                    Err(message) => {
                        session.record(&found.pack_path, &format!("cannot read {}: {message}", found.file_name));
                        ReadResult::Missing
                    }
                }
            });
            let catalog = std::sync::Arc::new(catalog);
            session.remember_catalog(key, catalog.clone());
            VisualsVmdCatalogResult { success: true, error: None, catalog: Some((*catalog).clone()) }
        })
        .await
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![
        visuals_session_open,
        visuals_reset,
        visuals_session_diagnostics,
        visuals_search,
        visuals_resolve,
        visuals_read_vmd,
        visuals_vmd_catalog
    ]
}
