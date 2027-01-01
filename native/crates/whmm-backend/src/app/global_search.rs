use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde::Deserialize;
use serde_json::{Value, json};
use whmm_core::json::Json;
use whmm_search::{ResultKind, SearchTarget, TargetKind};

use super::feature::{confirm::compute_vanilla_pack_paths, inputs::RealOps};
use super::folders::{node_join, node_resolve};
use super::{AppApi, games};
use crate::backend::CancelToken;
use crate::error::CommandError;
use crate::events::WindowTarget;
use crate::pack_search::{pack_search, PackSearchArgs};
use crate::registry::json_text;
use crate::search::{GlobalSearchArgs, run_global_search};
use crate::vanilla_loc_store::{LocFileOrder, localisation_pack_names};

#[derive(Default)]
struct WindowSearch {
    gate: tokio::sync::Mutex<()>,
    active: Mutex<Option<CancelToken>>,
}

impl WindowSearch {
    fn cancel(&self) {
        if let Some(active) = self.active.lock().unwrap_or_else(|error| error.into_inner()).take() {
            active.cancel();
        }
    }
}

/// One search scope per window: a viewer window by its label, `None` for the main window.
#[derive(Default)]
pub(crate) struct SearchOwner(Mutex<HashMap<Option<String>, Arc<WindowSearch>>>);

impl SearchOwner {
    fn scopes(&self) -> std::sync::MutexGuard<'_, HashMap<Option<String>, Arc<WindowSearch>>> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn scope(&self, viewer: Option<&str>) -> Arc<WindowSearch> {
        self.scopes().entry(viewer.map(str::to_owned)).or_default().clone()
    }

    pub(crate) fn cancel(&self, viewer: Option<&str>) {
        let scope = self.scopes().get(&viewer.map(str::to_owned)).cloned();
        if let Some(scope) = scope {
            scope.cancel();
        }
    }

    pub(crate) fn cancel_all(&self) {
        for scope in self.scopes().values() {
            scope.cancel();
        }
    }

    /// Cancels a closed viewer window's search and forgets the window; a search still running keeps its own scope.
    pub(crate) fn close(&self, window: &str) {
        let scope = self.scopes().remove(&Some(window.to_owned()));
        if let Some(scope) = scope {
            scope.cancel();
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Source {
    Vanilla,
    OpenPacks,
    EnabledMods,
    AllMods,
    Pack { path: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Selection {
    sources: Vec<Source>,
    kinds: HashMap<ResultKind, bool>,
}

#[derive(Clone, Default)]
pub(super) struct CatalogPack {
    pub(super) path: String,
    pub(super) name: String,
    pub(super) human_name: String,
    pub(super) deleted: bool,
}

pub(super) fn catalog_pack(value: &Json) -> Option<CatalogPack> {
    let text = |key| {
        value
            .get(key)
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let path = text("path");
    if path.is_empty() {
        return None;
    }
    Some(CatalogPack {
        path,
        name: text("name"),
        human_name: text("humanName"),
        deleted: value.get("isDeleted").is_some_and(Json::is_truthy),
    })
}

pub(super) fn key(path: &str) -> String {
    node_resolve(path).to_lowercase()
}

pub(super) fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
}

fn targets(
    selection: Selection,
    open: &[CatalogPack],
    enabled: &[CatalogPack],
    all: &[CatalogPack],
    packs: &crate::packs::PackRegistry,
) -> Vec<SearchTarget> {
    let kinds: Vec<_> = [
        ResultKind::Db,
        ResultKind::Loc,
        ResultKind::Text,
        ResultKind::RigidModel,
    ]
    .into_iter()
    .filter(|kind| selection.kinds.get(kind).copied().unwrap_or(false))
    .collect();
    let mut result = Vec::new();
    let mut paths_seen = HashSet::new();
    let mut vanilla_seen = false;
    for source in selection.sources {
        let explicit;
        let group = match source {
            Source::Vanilla => {
                if !vanilla_seen {
                    result.push(SearchTarget {
                        kind: TargetKind::Vanilla,
                        path: None,
                        label: "Vanilla".into(),
                        kinds: kinds.clone(),
                        has_unsaved_changes: None,
                    });
                    vanilla_seen = true;
                }
                continue;
            }
            Source::OpenPacks => open,
            Source::EnabledMods => enabled,
            Source::AllMods => all,
            Source::Pack { path } => {
                let path_key = key(&path);
                let mut pack = open
                    .iter()
                    .chain(enabled)
                    .chain(all)
                    .find(|item| key(&item.path) == path_key)
                    .cloned()
                    .unwrap_or_default();
                pack.path = path;
                explicit = [pack];
                &explicit
            }
        };
        for pack in group {
            if pack.deleted || pack.path.is_empty() || !paths_seen.insert(key(&pack.path)) {
                continue;
            }
            let label = [
                pack.human_name.trim(),
                pack.name.trim(),
                basename(&pack.path),
            ]
            .into_iter()
            .find(|text| !text.is_empty())
            .unwrap_or(&pack.path);
            result.push(SearchTarget {
                kind: TargetKind::Pack,
                path: Some(pack.path.clone()),
                label: label.to_owned(),
                kinds: kinds.clone(),
                has_unsaved_changes: Some(packs.has_staged_upserts(&pack.path)),
            });
        }
    }
    result
}

/// Which vanilla caches a search has to build: only what a vanilla target asks for.
#[derive(Debug, PartialEq, Eq)]
struct VanillaSources {
    db: bool,
    loc: bool,
    files: bool,
}

fn vanilla_sources_needed(targets: &[SearchTarget]) -> VanillaSources {
    let wants = |kind| {
        targets
            .iter()
            .any(|target| target.kind == TargetKind::Vanilla && target.wants(kind))
    };
    VanillaSources {
        db: wants(ResultKind::Db),
        loc: wants(ResultKind::Loc),
        files: wants(ResultKind::Text) || wants(ResultKind::RigidModel),
    }
}

fn empty_response(search_id: &str, canceled: bool, error: Option<String>) -> String {
    let mut result = json!({"success": error.is_none(), "searchId": search_id, "canceled": canceled, "truncated": false,
        "results": [], "counts": {"db": 0, "loc": 0, "text": 0, "rigidModel": 0}, "targetsSearched": 0,
        "filesScanned": 0, "skippedFiles": [], "warnings": [], "elapsedMs": 0});
    if let Some(error) = error {
        result["error"] = error.into();
    }
    result.to_string()
}

impl AppApi<'_> {
    /// The raw pack files that hold `search_term`, in the order of `pack_paths`.
    pub async fn search_inside_packs_text(&self, search_term: String, pack_paths: Vec<String>) -> Result<String, CommandError> {
        let args = PackSearchArgs { search_term, pack_paths };
        json_text(&self.backend.run(None, |ctx| pack_search(ctx, args)).await?)
    }

    /// `viewer` is the label of the viewer window that asks, `None` for the main window.
    pub fn cancel_desktop_search(&self, viewer: Option<&str>) {
        self.state().global_search.cancel(viewer);
    }

    pub async fn run_desktop_search(&self, request_json: &str, viewer: Option<&str>) -> String {
        let mut request: Value = match serde_json::from_str(request_json) {
            Ok(value) => value,
            Err(error) => return empty_response("", false, Some(error.to_string())),
        };
        let search_id = request
            .get("searchId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let selection: Selection = match serde_json::from_value(request.clone()) {
            Ok(value) => value,
            Err(error) => return empty_response(&search_id, false, Some(error.to_string())),
        };
        let state = self.state();
        let scope = state.global_search.scope(viewer);
        let ctx = self.backend.standalone_context();
        let token = ctx.cancel_token();
        let generation = self.cache_generation();
        if let Some(previous) = scope
            .active
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .replace(token.clone())
        {
            previous.cancel();
        }
        let _running = scope.gate.lock().await;
        let run = async {
            if token.is_cancelled() || self.cache_generation() != generation {
                return Err(CommandError::cancelled());
            }
            let (index, schema_path, language, english, enabled, mut all) = state.read(|inner| {
                let index = state
                    .index_request_of(inner)
                    .map_err(CommandError::internal)?;
                let facts = inner
                    .facts
                    .as_ref()
                    .ok_or_else(|| CommandError::internal("The app state is not initialised"))?;
                let schema = games::schema_file_name(&index.game)
                    .ok_or_else(|| CommandError::invalid_args("Unsupported game"))?;
                let mods = |key| {
                    inner
                        .fields
                        .get(key)
                        .and_then(Json::as_arr)
                        .into_iter()
                        .flatten()
                        .filter_map(catalog_pack)
                        .collect::<Vec<_>>()
                };
                let language = inner
                    .fields
                    .get("currentLanguage")
                    .and_then(Json::as_str)
                    .map(str::to_owned);
                let english = inner
                    .fields
                    .get("isUsingEnglishLocalizations")
                    .is_some_and(Json::is_truthy);
                Ok::<_, CommandError>((
                    index,
                    node_join(&[&facts.schema_dir, schema]),
                    language,
                    english,
                    mods("enabledMods"),
                    mods("allMods"),
                ))
            })?;
            if all.is_empty() && selection.sources.iter().any(|source| matches!(source, Source::AllMods)) {
                let mods = self.list_mods().await?;
                let mods = Json::parse(&mods).map_err(|error| CommandError::internal(error.to_string()))?;
                all = mods.as_arr().into_iter().flatten().filter_map(catalog_pack).collect();
            }
            // A viewer window searches its own tabs; the main window what any viewer window has open.
            let open_paths = match viewer {
                Some(window) => {
                    let viewers = state.viewer.lock().unwrap_or_else(|error| error.into_inner());
                    viewers.0.get(window).map(|session| session.snapshot.open_pack_paths.clone()).unwrap_or_default()
                }
                None => state.viewer_open_paths(),
            };
            let open: Vec<_> = open_paths
                .iter()
                .map(|path| CatalogPack {
                    path: path.clone(),
                    name: basename(path).into(),
                    ..Default::default()
                })
                .collect();
            let enabled: Vec<_> = enabled.into_iter().filter(|pack| !pack.deleted).collect();
            let targets = targets(selection, &open, &enabled, &all, &state.packs);
            let needed = vanilla_sources_needed(&targets);
            let data_folder = index.data_folder.as_deref().unwrap_or_default();
            let ops = RealOps {
                backend: self.backend.clone(),
                token: Some(token.clone()),
            };
            let db = if needed.db {
                state
                    .ensure_db_cache(
                        &ops,
                        &index.game,
                        data_folder,
                        &schema_path,
                        &index.user_data_path,
                    )
                    .await?
                    .0
            } else {
                None
            };
            let loc = if needed.loc && !data_folder.is_empty() && !token.is_cancelled()
            {
                let paths =
                    localisation_pack_names(&index.pack_names, language.as_deref(), english)
                        .iter()
                        .map(|name| node_join(&[data_folder, name]))
                        .collect();
                state
                    .ensure_loc_cache(
                        &ops,
                        &index.game,
                        paths,
                        LocFileOrder::Gui,
                        &index.user_data_path,
                    )
                    .await?
                    .path
            } else {
                None
            };
            let pack_index = if !token.is_cancelled()
                && needed.files
            {
                state.resolve_index(&ops, &index, true).await.arg
            } else {
                None
            };
            if token.is_cancelled() || self.cache_generation() != generation {
                return Err(CommandError::cancelled());
            }
            request["targets"] = json!(targets);
            request["game"] = index.game.clone().into();
            request["schemaPath"] = schema_path.into();
            request["vanillaDbCachePath"] = json!(db);
            request["vanillaLocCachePath"] = json!(loc);
            request["vanillaPackIndex"] = json!(pack_index);
            request["vanillaPackPathsInLoadOrder"] =
                json!(compute_vanilla_pack_paths(data_folder, &index.pack_names));
            let args: GlobalSearchArgs = serde_json::from_value(request)
                .map_err(|error| CommandError::invalid_args(error.to_string()))?;
            let window = if viewer.is_some() {
                WindowTarget::Viewer
            } else {
                WindowTarget::Main
            };
            run_global_search(ctx, args, Some(window)).await
        }
        .await;
        if self.cache_generation() != generation {
            return empty_response(&search_id, true, None);
        }
        match run {
            Ok(result) => serde_json::to_string(&result)
                .unwrap_or_else(|error| empty_response(&search_id, false, Some(error.to_string()))),
            Err(error) if error.code == "CANCELLED" => empty_response(&search_id, true, None),
            Err(error) => empty_response(&search_id, token.is_cancelled(), Some(error.message)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_keeps_the_other_window_active() {
        let owner = SearchOwner::default();
        let windows = [None, Some("viewer"), Some("viewer-1")];
        let tokens = windows.map(|window| {
            let token = CancelToken::new();
            *owner.scope(window).active.lock().unwrap() = Some(token.clone());
            token
        });
        owner.cancel(Some("viewer"));
        assert!(tokens[1].is_cancelled());
        assert!(!tokens[0].is_cancelled() && !tokens[2].is_cancelled());

        // A closing window cancels its own search only; a running search keeps the scope it holds.
        let running = owner.scope(Some("viewer-1"));
        owner.close("viewer-1");
        assert!(tokens[2].is_cancelled());
        assert!(!tokens[0].is_cancelled());
        assert!(!Arc::ptr_eq(&running, &owner.scope(Some("viewer-1"))));
    }

    #[test]
    fn targets_keep_source_order_and_the_first_label_for_a_pack() {
        let enabled = [CatalogPack { path: "test.pack".into(), human_name: "Enabled".into(), ..Default::default() }];
        let all = [CatalogPack { path: "TEST.pack".into(), human_name: "All".into(), ..Default::default() }];
        let targets = targets(Selection {
            sources: vec![Source::EnabledMods, Source::Vanilla, Source::AllMods, Source::Vanilla],
            kinds: [(ResultKind::Text, true)].into_iter().collect(),
        }, &[], &enabled, &all, &Default::default());
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].label, "Enabled");
        assert_eq!(targets[0].kinds, vec![ResultKind::Text]);
        assert_eq!(targets[1].kind, TargetKind::Vanilla);
    }

    #[test]
    fn a_vanilla_cache_is_asked_for_only_when_a_vanilla_target_wants_its_kind() {
        let target = |kind, kinds: &[ResultKind]| SearchTarget { kind, path: None, label: String::new(), kinds: kinds.to_vec(), has_unsaved_changes: None };
        let needed = |targets: &[SearchTarget]| {
            let sources = vanilla_sources_needed(targets);
            (sources.db, sources.loc, sources.files)
        };
        let all = [ResultKind::Db, ResultKind::Loc, ResultKind::Text];
        assert_eq!(needed(&[target(TargetKind::Pack, &all)]), (false, false, false));
        assert_eq!(needed(&[target(TargetKind::Vanilla, &[ResultKind::Db])]), (true, false, false));
        assert_eq!(needed(&[target(TargetKind::Vanilla, &[ResultKind::Loc])]), (false, true, false));
        assert_eq!(needed(&[target(TargetKind::Vanilla, &[ResultKind::Text])]), (false, false, true));
        assert_eq!(needed(&[target(TargetKind::Vanilla, &[ResultKind::RigidModel])]), (false, false, true));
        assert_eq!(needed(&[target(TargetKind::Vanilla, &all), target(TargetKind::Pack, &[ResultKind::Db])]), (true, true, true));
        assert_eq!(needed(&[]), (false, false, false));
    }

    #[test]
    fn canceled_and_failed_responses_carry_every_field() {
        let canceled: Value = serde_json::from_str(&empty_response("s-1", true, None)).unwrap();
        assert_eq!((&canceled["success"], &canceled["canceled"], &canceled["searchId"]), (&json!(true), &json!(true), &json!("s-1")));
        assert_eq!(canceled["results"], json!([]));
        assert!(canceled.get("error").is_none());
        let failed: Value = serde_json::from_str(&empty_response("s-1", false, Some("boom".into()))).unwrap();
        assert_eq!((&failed["success"], &failed["canceled"], &failed["error"]), (&json!(false), &json!(false), &json!("boom")));
    }
}
