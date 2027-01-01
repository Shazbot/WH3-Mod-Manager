//! The Unit Viewer and Visuals members against a fake backend (scripted answers for `unit_viewer_build` and the others) and
//! fake cache and index operations: the handle (key, quick then full build, sharing, model-gone retry), the sessions (cap,
//! mods kept, expired strings), the answers of every member, the game-switch resets and the Visuals id and pack lists.
//! These are the tests the TypeScript `unitViewer*` and `visualsSession*` adapter tests moved to.
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use super::capture::{Feature, FeatureCaptureArgs, ModArg};
use super::buildings::Buildings;
use super::ancillaries::Ancillaries;
use super::env::AppEnv;
use super::ancillaries::AncillariesCommands;
use super::buildings::{BuildingsCommands, TableSchemaCommands};
use super::unit_viewer::{LookSides, ModVariants, UnitDetails, UnitViewerCommands};
use super::visuals::VisualsCommands;
use crate::ancillaries::{AncillariesBuildArgs, AncillariesBuildResult, AncillariesCatalogArgs, AncillariesDetailArgs};
use crate::app::state::AppState;
use crate::asset_editor_ipc::AssetEditorOpenArgs;
use crate::buildings::{BuildingsBuildArgs, BuildingsBuildResult, BuildingsCaiRowsArgs, BuildingsCatalogArgs, BuildingsLandmarksArgs, BuildingsRegionViewArgs};
use crate::esf_map::{EsfMapArgs, EsfMapResult};
use crate::schema_cache::TableSchemasArgs;
use crate::unit_viewer::{UnitViewerBuildArgs, UnitViewerBuildResult, UnitViewerCatalogArgs, UnitViewerDetailsArgs, UnitViewerLookChangesArgs, UnitViewerLookSidesArgs, UnitViewerModVariantsArgs, UnitViewerSignatureArgs};
use crate::visuals::VisualsUnitsArgs;
use crate::visuals_session::commands::{
    VisualsReadVmdArgs, VisualsReadVmdResult, VisualsResolvedFile, VisualsSearchArgs, VisualsSessionDiagnosticsArgs,
    VisualsSessionOpenArgs, VisualsVmdCatalogArgs,
};
use crate::visuals_session::extract::{VisualsExtractArgs, VisualsExtractResult, VisualsExtractSkipped};
use crate::visuals_session::{
    UnitViewerAssetsResolveArgs, UnitViewerAssetsResolveResult, UnitViewerBinClipsArgs, UnitViewerSkeletonAnimArgs,
    UnitViewerVmdCatalogArgs,
};
use whmm_features::buildings::icons::DiplomacyIcon;
use whmm_features::{ancillaries::pending::AncillariesPendingRows, buildings::pending::BuildingsPendingRows};
use super::feature_tests::{native, set_game, world, Shared, World};
use super::inputs::{Fut, Ops};
use super::args::{AppAncillariesDetailArgs, AppBuildingsRegionArgs};
use super::unit_viewer::{asset_pack_paths, handle_key, UnitViewer, EXPIRED};
use super::visuals::{mod_label, pack_lists, visuals_session_id, ExtractArgs, Visuals};
use crate::error::CommandError;
use crate::visuals_session::{open_helper_session, UnitViewerHelperSessionOpenArgs, UvHelperSessions};

struct FakeEnv {
    ops: Shared,
    /// Every command with its arguments as JSON (an absent option has no member).
    calls: Mutex<Vec<(String, Value)>>,
    /// The pending rows of every query that carried them, as JSON text in their order.
    pending: Mutex<Vec<(String, String)>>,
    script: Mutex<HashMap<String, VecDeque<Result<String, CommandError>>>>,
    sessions: UvHelperSessions,
    /// Holds the full (not `cacheOnly`) builds until notified; `entered` says one is held.
    hold_full: Mutex<Option<Arc<tokio::sync::Notify>>>,
    entered: std::sync::atomic::AtomicBool,
}

/// Adds the member when the option is set.
fn opt(args: &mut Value, key: &str, value: &Option<impl serde::Serialize>) {
    if let Some(value) = value {
        args[key] = json!(value);
    }
}

fn mods_json<'a>(mods: impl Iterator<Item = (&'a String, Option<f64>, Option<f64>)>) -> Value {
    mods.map(|(path, load_order, changed)| {
        let mut entry = json!({ "path": path });
        opt(&mut entry, "loadOrder", &load_order);
        opt(&mut entry, "lastChangedLocal", &changed);
        entry
    })
    .collect()
}

/// The arguments every feature build has.
macro_rules! build_json {
    ($args:ident) => {{
        let mut args = json!({
            "game": $args.game, "language": $args.language, "schemaPath": $args.schema_path, "dbPackPath": $args.db_pack_path,
            "vanillaTablePackPaths": $args.vanilla_table_pack_paths, "vanillaPackIndex": $args.vanilla_pack_index.as_ref().map(index_json),
            "vanillaPackPaths": $args.vanilla_pack_paths, "cachePath": $args.cache_path, "appVersion": $args.app_version,
            "mods": mods_json($args.mods.iter().map(|m| (&m.path, m.load_order, m.last_changed_local))),
        });
        opt(&mut args, "vanillaDbCachePath", &$args.vanilla_db_cache_path);
        opt(&mut args, "vanillaLocCachePath", &$args.vanilla_loc_cache_path);
        args
    }};
}

fn index_json(index: &crate::vanilla_pack_cache::VanillaPackIndexArg) -> Value {
    json!({ "identity": { "game": index.identity.game, "dataFolder": index.identity.data_folder }, "path": index.path })
}

fn parsed<T: serde::de::DeserializeOwned>(text: &str) -> T {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("bad scripted answer ({e}): {text}"))
}

/// The members of a scripted build answer.
#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Build {
    signature: String,
    ready: bool,
    icon_generation: u32,
    degraded: bool,
    diplomacy_icons: Vec<DiplomacyIcon>,
}

impl FakeEnv {
    fn new(w: &World) -> Self {
        Self { ops: Shared(w.ops.clone()), calls: Mutex::default(), pending: Mutex::default(), script: Mutex::default(), sessions: UvHelperSessions::default(), hold_full: Mutex::default(), entered: Default::default() }
    }

    /// The next answers of a command; the last one repeats.
    fn say(&self, name: &str, answers: Vec<Result<String, CommandError>>) {
        self.script.lock().unwrap().insert(name.to_owned(), answers.into());
    }

    fn calls_of(&self, name: &str) -> Vec<Value> {
        self.calls.lock().unwrap().iter().filter(|(called, _)| called == name).map(|(_, args)| args.clone()).collect()
    }

    /// Records the call and answers it from the script, converted by `typed`.
    fn answer<'a, T: Send + 'a>(&'a self, name: &'static str, args: Value, typed: impl FnOnce(String) -> T + Send + 'a) -> Fut<'a, Result<T, CommandError>> {
        let hold = if name == "unit_viewer_build" && args.get("cacheOnly").is_none() { self.hold_full.lock().unwrap().take() } else { None };
        self.calls.lock().unwrap().push((name.to_owned(), args));
        let answer = {
            let mut script = self.script.lock().unwrap();
            match script.get_mut(name) {
                Some(queue) if queue.len() > 1 => queue.pop_front(),
                Some(queue) => queue.front().cloned(),
                None => None,
            }
        };
        Box::pin(async move {
            if let Some(gate) = hold {
                self.entered.store(true, std::sync::atomic::Ordering::SeqCst);
                gate.notified().await;
            }
            answer.unwrap_or_else(|| Err(CommandError::internal(format!("{name} was not scripted")))).map(typed)
        })
    }

    fn text(&self, name: &'static str, args: Value) -> Fut<'_, Result<String, CommandError>> {
        self.answer(name, args, |text| text)
    }

    /// Records the pending rows of a query.
    fn note_pending(&self, name: &str, args: &mut Value, rows: &Option<impl serde::Serialize>) {
        if let Some(rows) = rows {
            self.pending.lock().unwrap().push((name.to_owned(), serde_json::to_string(rows).unwrap()));
        }
        opt(args, "pendingRows", rows);
    }
}

impl AppEnv for FakeEnv {
    fn ops(&self) -> &dyn Ops {
        &self.ops
    }

    fn open_uv_session(&self, open: UnitViewerHelperSessionOpenArgs, mods: Vec<ModArg>) -> Result<(), CommandError> {
        open_helper_session(&self.sessions, open, mods)
    }

    fn open_uv_child_session(&self, parent: &str, child: &str, asset_pack_paths: Vec<String>, mods: Vec<ModArg>) -> bool {
        self.sessions.open_child(parent, child, asset_pack_paths, mods)
    }

    fn uv_session_mods(&self, session_id: &str) -> Option<Vec<ModArg>> {
        self.sessions.get(session_id).map(|session| session.enabled_mods.clone())
    }
}

impl UnitViewerCommands for FakeEnv {
    fn unit_viewer_build(&self, a: UnitViewerBuildArgs) -> Fut<'_, Result<UnitViewerBuildResult, CommandError>> {
        let mut args = build_json!(a);
        args["modelCachePath"] = json!(a.model_cache_path);
        opt(&mut args, "cacheOnly", &a.cache_only);
        self.answer("unit_viewer_build", args, |text| {
            let b: Build = parsed(&text);
            UnitViewerBuildResult { signature: b.signature, icon_load_plan: vec![], core_from_cache: false, model_from_cache: false, ready: b.ready, icon_generation: b.icon_generation, degraded: b.degraded }
        })
    }

    fn unit_viewer_parts(&self, a: UnitViewerSignatureArgs) -> Fut<'_, Result<String, CommandError>> {
        self.text("unit_viewer_parts", json!({ "signature": a.signature }))
    }

    fn unit_viewer_catalog(&self, a: UnitViewerCatalogArgs) -> Fut<'_, Result<String, CommandError>> {
        self.text("unit_viewer_catalog", json!({ "signature": a.signature, "iconGeneration": a.icon_generation }))
    }

    fn unit_viewer_details(&self, a: UnitViewerDetailsArgs) -> Fut<'_, Result<Option<UnitDetails>, CommandError>> {
        self.answer("unit_viewer_details", json!({ "signature": a.signature, "unitKey": a.unit_key }), |text| {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Details {
                unit: Box<serde_json::value::RawValue>,
                icon_paths: Vec<String>,
            }
            parsed::<Option<Details>>(&text).map(|d| UnitDetails { unit: d.unit.get().to_owned(), icon_paths: d.icon_paths })
        })
    }

    fn unit_viewer_mod_variants(&self, a: UnitViewerModVariantsArgs) -> Fut<'_, Result<Option<ModVariants>, CommandError>> {
        let build = a.build.as_ref().map(|b| mods_json(b.mods.iter().map(|m| (&m.path, m.load_order, m.last_changed_local))));
        self.answer("unit_viewer_mod_variants", json!({ "signature": a.signature, "unitKey": a.unit_key, "build": build }), |text| {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Answer {
                json: Box<serde_json::value::RawValue>,
                icon_paths: Vec<String>,
            }
            parsed::<Option<Answer>>(&text).map(|a| ModVariants { json: a.json.get().to_owned(), icon_paths: a.icon_paths })
        })
    }

    fn unit_viewer_look_changes(&self, a: UnitViewerLookChangesArgs) -> Fut<'_, Result<String, CommandError>> {
        self.text("unit_viewer_look_changes", json!({ "signature": a.signature }))
    }

    fn unit_viewer_look_sides(&self, a: UnitViewerLookSidesArgs) -> Fut<'_, Result<Option<LookSides>, CommandError>> {
        self.answer("unit_viewer_look_sides", json!({ "signature": a.signature, "unitKey": a.unit_key }), |_| None)
    }

    fn unit_viewer_assets_resolve(&self, a: UnitViewerAssetsResolveArgs) -> Fut<'_, Result<UnitViewerAssetsResolveResult, CommandError>> {
        self.answer("unit_viewer_assets_resolve", json!({ "sessionId": a.session_id, "paths": a.paths, "warm": a.warm }), |text| {
            let v: Value = parsed(&text);
            UnitViewerAssetsResolveResult { resolved: serde_json::from_value(v["resolved"].clone()).unwrap(), expired: v["expired"] == true }
        })
    }

    fn unit_viewer_vmd_catalog(&self, a: UnitViewerVmdCatalogArgs) -> Fut<'_, Result<String, CommandError>> {
        let mut args = json!({ "sessionId": a.session_id });
        opt(&mut args, "assetPath", &a.asset_path);
        self.text("unit_viewer_vmd_catalog", args)
    }

    fn unit_viewer_bin_clips(&self, a: UnitViewerBinClipsArgs) -> Fut<'_, Result<String, CommandError>> {
        let mut args = json!({ "sessionId": a.session_id });
        opt(&mut args, "tableName", &a.table_name);
        opt(&mut args, "profile", &a.profile);
        self.text("unit_viewer_bin_clips", args)
    }

    fn unit_viewer_skeleton_anim(&self, a: UnitViewerSkeletonAnimArgs) -> Fut<'_, Result<String, CommandError>> {
        let mut args = json!({ "sessionId": a.session_id });
        opt(&mut args, "assetPath", &a.asset_path);
        self.text("unit_viewer_skeleton_anim", args)
    }
}

impl VisualsCommands for FakeEnv {
    fn visuals_units(&self, a: VisualsUnitsArgs) -> Fut<'_, Result<String, CommandError>> {
        let mods: Vec<Value> = a.mods.iter().map(|m| json!({ "path": m.path, "label": m.label })).collect();
        let mut args = json!({
            "game": a.game, "schemaPath": a.schema_path, "dbPackPath": a.db_pack_path, "vanillaLocCachePath": a.vanilla_loc_cache_path,
            "mods": mods, "cachePath": a.cache_path, "appVersion": a.app_version,
        });
        opt(&mut args, "vanillaDbCachePath", &a.vanilla_db_cache_path);
        self.text("visuals_units", args)
    }

    fn visuals_session_open(&self, a: VisualsSessionOpenArgs) -> Fut<'_, Result<(), CommandError>> {
        let mut args = json!({
            "sessionId": a.session_id, "game": a.game, "vanillaPackPaths": a.vanilla_pack_paths, "modPackPaths": a.mod_pack_paths,
            "cachePath": a.cache_path, "appVersion": a.app_version,
        });
        opt(&mut args, "prefill", &a.prefill);
        self.answer("visuals_session_open", args, |_| ())
    }

    fn visuals_session_diagnostics(&self, a: VisualsSessionDiagnosticsArgs) -> Fut<'_, Result<Vec<String>, CommandError>> {
        self.answer("visuals_session_diagnostics", json!({ "sessionId": a.session_id }), |text| {
            serde_json::from_value(parsed::<Value>(&text)["diagnostics"].clone()).unwrap()
        })
    }

    fn visuals_search(&self, a: VisualsSearchArgs) -> Fut<'_, Result<String, CommandError>> {
        let mut args = json!({ "sessionId": a.session_id });
        opt(&mut args, "query", &a.query);
        opt(&mut args, "offset", &a.offset);
        opt(&mut args, "limit", &a.limit);
        self.text("visuals_search", args)
    }

    fn visuals_read_vmd(&self, a: VisualsReadVmdArgs) -> Fut<'_, Result<VisualsReadVmdResult, CommandError>> {
        self.answer("visuals_read_vmd", json!({ "sessionId": a.session_id, "fileName": a.file_name }), |text| {
            let v: Value = parsed(&text);
            VisualsReadVmdResult {
                success: v["success"] == true,
                error: v["error"].as_str().map(str::to_owned),
                text: v["text"].as_str().map(str::to_owned),
                resolved: v.get("resolved").map(|r| VisualsResolvedFile {
                    pack_path: r["packPath"].as_str().unwrap().to_owned(),
                    file_name: r["fileName"].as_str().unwrap().to_owned(),
                }),
            }
        })
    }

    fn visuals_vmd_catalog(&self, a: VisualsVmdCatalogArgs) -> Fut<'_, Result<String, CommandError>> {
        self.text("visuals_vmd_catalog", json!({ "sessionId": a.session_id, "assetPath": a.asset_path }))
    }

    fn visuals_extract(&self, a: VisualsExtractArgs) -> Fut<'_, Result<VisualsExtractResult, CommandError>> {
        let mut args = json!({ "sessionId": a.session_id });
        opt(&mut args, "outputDirectory", &a.output_directory);
        opt(&mut args, "filePaths", &a.file_paths);
        opt(&mut args, "preserveFolders", &a.preserve_folders);
        opt(&mut args, "preferredPackPath", &a.preferred_pack_path);
        opt(&mut args, "excludeCommonTextures", &a.exclude_common_textures);
        opt(&mut args, "recursive", &a.recursive);
        self.answer("visuals_extract", args, |text| {
            let v: Value = parsed(&text);
            VisualsExtractResult {
                success: v["success"] == true,
                written_count: v["writtenCount"].as_u64().unwrap_or(0) as usize,
                skipped: v["skipped"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|s| VisualsExtractSkipped { name: s["name"].as_str().unwrap().to_owned(), reason: s["reason"].as_str().unwrap().to_owned() })
                    .collect(),
                error: v["error"].as_str().map(str::to_owned),
            }
        })
    }

    fn asset_editor_open(&self, a: AssetEditorOpenArgs) -> Fut<'_, Result<String, CommandError>> {
        let mut args = json!({ "sessionId": a.session_id, "packInternalPath": a.pack_internal_path, "mode": a.mode });
        opt(&mut args, "preferredPackPath", &a.preferred_pack_path);
        self.text("asset_editor_open", args)
    }
}

impl TableSchemaCommands for FakeEnv {
    fn table_schemas(&self, a: TableSchemasArgs) -> Fut<'_, Result<String, CommandError>> {
        let args = json!({ "game": a.game, "schemaPath": a.schema_path, "dbPackPath": a.db_pack_path, "userDataPath": a.user_data_path, "tables": a.tables });
        self.answer("table_schemas", args, |text| whmm_core::json::Json::parse(&text).unwrap().get("schemas").unwrap().to_json_string())
    }
}

impl BuildingsCommands for FakeEnv {
    fn buildings_build(&self, a: BuildingsBuildArgs) -> Fut<'_, Result<BuildingsBuildResult, CommandError>> {
        let mut args = build_json!(a);
        args["modelCachePath"] = json!(a.model_cache_path);
        opt(&mut args, "dataFolder", &a.data_folder);
        opt(&mut args, "startposSlotTemplateCachePath", &a.startpos_slot_template_cache_path);
        opt(&mut args, "cacheOnly", &a.cache_only);
        self.answer("buildings_build", args, |text| {
            let b: Build = parsed(&text);
            BuildingsBuildResult {
                signature: b.signature,
                ready: b.ready,
                model_from_cache: false,
                core_from_cache: false,
                icon_load_plan: vec![],
                icon_generation: b.icon_generation,
                icon_path_by_base_name: Default::default(),
                building_icon_paths: vec![],
                diplomacy_icons: b.diplomacy_icons,
                faction_flag_paths: vec![],
                degraded: b.degraded,
            }
        })
    }

    fn buildings_catalog(&self, a: BuildingsCatalogArgs) -> Fut<'_, Result<String, CommandError>> {
        let mut args = json!({ "signature": a.signature, "iconGeneration": a.icon_generation });
        self.note_pending("buildings_catalog", &mut args, &a.pending_rows);
        self.text("buildings_catalog", args)
    }

    fn buildings_region_view(&self, a: BuildingsRegionViewArgs) -> Fut<'_, Result<String, CommandError>> {
        let mut args = json!({ "signature": a.signature, "iconGeneration": a.icon_generation, "query": a.query });
        self.note_pending("buildings_region_view", &mut args, &a.pending_rows);
        self.text("buildings_region_view", args)
    }

    fn buildings_landmarks(&self, a: BuildingsLandmarksArgs) -> Fut<'_, Result<String, CommandError>> {
        let args = json!({ "signature": a.signature, "iconGeneration": a.icon_generation, "query": a.query });
        self.text("buildings_landmarks", args)
    }

    fn buildings_cai_rows(&self, a: BuildingsCaiRowsArgs) -> Fut<'_, Result<String, CommandError>> {
        let mut args = json!({ "signature": a.signature, "chainKey": a.chain_key });
        self.note_pending("buildings_cai_rows", &mut args, &a.pending_rows);
        self.text("buildings_cai_rows", args)
    }

    fn esf_map(&self, a: EsfMapArgs) -> Fut<'_, Result<EsfMapResult, CommandError>> {
        let b = &a.build;
        let mods: Vec<Value> = b.mods.iter().map(|m| json!({ "path": m.path })).collect();
        let urls: Vec<Value> = a.diplomacy_icon_urls.iter().map(|icon| json!({ "key": icon.key, "url": icon.url })).collect();
        let args = json!({
            "build": {
                "game": b.game, "dataFolder": b.data_folder, "vanillaPackPaths": b.vanilla_pack_paths,
                "englishLocalizationPackPaths": b.english_localization_pack_paths,
                "vanillaPackIndex": b.vanilla_pack_index.as_ref().map(index_json), "mods": mods, "campaign": b.campaign,
            },
            "buildingsSignature": a.buildings_signature, "iconGeneration": a.icon_generation, "diplomacyIconUrls": urls,
            "appVersion": a.app_version, "cachePath": a.cache_path, "imageDir": a.image_dir,
        });
        self.answer("esf_map", args, |text| {
            let v: Value = parsed(&text);
            EsfMapResult { payload_json: v["payloadJson"].as_str().unwrap().to_owned(), source: String::new(), timings: vec![] }
        })
    }
}

impl AncillariesCommands for FakeEnv {
    fn ancillaries_build(&self, a: AncillariesBuildArgs) -> Fut<'_, Result<AncillariesBuildResult, CommandError>> {
        let mut args = build_json!(a);
        args["modelCachePath"] = json!(a.model_cache_path);
        opt(&mut args, "cacheOnly", &a.cache_only);
        self.answer("ancillaries_build", args, |text| {
            let b: Build = parsed(&text);
            AncillariesBuildResult { signature: b.signature, ready: b.ready, model_from_cache: false, core_from_cache: false, icon_load_plan: vec![], icon_generation: b.icon_generation, degraded: b.degraded }
        })
    }

    fn ancillaries_catalog(&self, a: AncillariesCatalogArgs) -> Fut<'_, Result<String, CommandError>> {
        let mut args = json!({ "signature": a.signature, "iconGeneration": a.icon_generation });
        self.note_pending("ancillaries_catalog", &mut args, &a.pending_rows);
        self.text("ancillaries_catalog", args)
    }

    fn ancillaries_detail(&self, a: AncillariesDetailArgs) -> Fut<'_, Result<String, CommandError>> {
        let mut args = json!({ "signature": a.signature, "iconGeneration": a.icon_generation, "key": a.key });
        self.note_pending("ancillaries_detail", &mut args, &a.pending_rows);
        self.text("ancillaries_detail", args)
    }

    /// No answer here has effects, so there are no tooltips to ask for.
    fn ability_tooltips<'a>(&'a self, _: &'a AppState, _: &'a [ModArg], _: &'a [String]) -> Fut<'a, Result<Option<String>, CommandError>> {
        Box::pin(async { Ok(None) })
    }
}

fn build_answer(ready: bool, signature: &str, generation: u32, degraded: bool) -> Result<String, CommandError> {
    Ok(json!({
        "signature": signature, "iconLoadPlan": [], "coreFromCache": false, "modelFromCache": ready && signature == "FROM-DISK",
        "ready": ready, "iconGeneration": generation, "degraded": degraded
    })
    .to_string())
}

fn gone(code: &str) -> Result<String, CommandError> {
    Err(CommandError::new(code, "The unit viewer data was rebuilt for other mods; build it again"))
}

fn a_mod(path: &str, load_order: f64, changed: f64) -> ModArg {
    ModArg { path: path.into(), name: Some(path.into()), human_name: None, load_order: Some(load_order), last_changed_local: Some(changed) }
}

fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
}

#[tokio::test]
async fn buildings_handle_is_warm_until_close_handles_then_rebuilds() {
    let w=world("buildings-host");let env=FakeEnv::new(&w);
    env.say("buildings_build",vec![Ok(json!({"ready":true,"signature":"B1","iconGeneration":3,"degraded":false,"diplomacyIcons":[{"key":"peace","path":"ui\\peace.png"}]}).to_string()),Ok(json!({"ready":true,"signature":"B2","iconGeneration":4,"degraded":false,"diplomacyIcons":[]}).to_string())]);
    env.say("buildings_region_view",vec![Ok(r#"{"view":{"regions":[]}}"#.into())]);
    let buildings=Buildings{state:&w.state,env:&env};let mods=vec![a_mod("m.pack",1.0,2.0)];
    assert_eq!(parse(&buildings.region_view(mods.clone(),json!({}),None).await)["success"],true);
    assert_eq!(parse(&buildings.region_view(mods.clone(),json!({}),None).await)["success"],true);
    assert_eq!(env.calls_of("buildings_build").len(),1,"warm handle reused");
    w.state.feature.close_handles();
    buildings.region_view(mods,json!({}),None).await;
    assert_eq!(env.calls_of("buildings_build").len(),2,"every game switch clears the handle");
}

#[tokio::test]
async fn ancillary_model_gone_rebuilds_once_from_the_captured_mods() {
    let w=world("ancillaries-host");let env=FakeEnv::new(&w);
    env.say("ancillaries_build",vec![Ok(json!({"ready":true,"signature":"A1","iconGeneration":2,"degraded":false}).to_string()),Ok(json!({"ready":true,"signature":"A2","iconGeneration":3,"degraded":false}).to_string())]);
    env.say("ancillaries_detail",vec![Err(CommandError::new("ANCILLARIES_MODEL_STALE","stale")),Ok(r#"{"detail":{"effects":[]}}"#.into())]);
    let anc=Ancillaries{state:&w.state,env:&env};
    let text=anc.detail(vec![a_mod("a.pack",1.0,5.0)],"key",None).await;
    assert_eq!(text,r#"{"success":true,"detail":{"effects":[]}}"#);
    assert_eq!(env.calls_of("ancillaries_build").len(),2);
    assert_eq!(env.calls_of("ancillaries_detail").len(),2);
    assert_eq!(env.calls_of("ancillaries_build")[1]["mods"][0]["path"],"a.pack");
}

// ---- key, asset pack paths -----------------------------------------------------------------------------------------

#[test]
fn the_handle_key_is_deterministic_and_changes_with_each_input_that_matters() {
    let w = world("uv-key");
    let capture_of = |w: &World, mods: Vec<ModArg>| w.state.capture_feature(&FeatureCaptureArgs { feature: Feature::UnitViewer, mods }).unwrap().unwrap();
    let mods = vec![a_mod("a.pack", 1.0, 5.0), a_mod("b.pack", 2.0, 6.0)];
    let key = handle_key(&capture_of(&w, mods.clone()));
    assert_eq!(key.len(), 64);
    assert_eq!(handle_key(&capture_of(&w, mods.clone())), key, "the same inputs give the same key");
    let differs = |other: Vec<ModArg>| assert_ne!(handle_key(&capture_of(&w, other)), key);
    differs(vec![a_mod("a.pack", 1.0, 5.0)]);
    differs(vec![a_mod("a2.pack", 1.0, 5.0), a_mod("b.pack", 2.0, 6.0)]);
    differs(vec![a_mod("a.pack", 9.0, 5.0), a_mod("b.pack", 2.0, 6.0)]);
    differs(vec![a_mod("a.pack", 1.0, 99.0), a_mod("b.pack", 2.0, 6.0)]);
    differs(vec![a_mod("b.pack", 2.0, 6.0), a_mod("a.pack", 1.0, 5.0)]);
    // The English option is not part of it (a changed option does not rebuild the model: its signature covers the loc identity).
    let data = w.data();
    set_game(&w.state, "wh3", &data, &["db.pack", "local_en.pack"], Some("en"), true);
    assert_eq!(handle_key(&capture_of(&w, mods.clone())), key);
    set_game(&w.state, "wh3", &data, &["db.pack", "local_en.pack"], Some("fr"), false);
    assert_ne!(handle_key(&capture_of(&w, mods.clone())), key, "the language is");
    set_game(&w.state, "wh3", &w.dir.join("other-data").to_string_lossy(), &["db.pack"], Some("en"), false);
    assert_ne!(handle_key(&capture_of(&w, mods)), key, "the data folder is");
}

#[test]
fn the_asset_pack_paths_are_the_vanilla_packs_without_audio_movies_terrain_and_tile_then_the_mods_reversed() {
    let names: Vec<String> = ["audio_x.pack", "data.pack", "movies.pack", "movies_2.pack", "terrain.pack", "tile.pack", "variants.pack"].map(String::from).to_vec();
    let mods = vec![a_mod("C:\\m\\first.pack", 1.0, 1.0), a_mod("C:\\m\\second.pack", 2.0, 1.0)];
    assert_eq!(
        asset_pack_paths("C:\\g\\data", &names, &mods),
        vec![native("C:\\g\\data\\data.pack"), native("C:\\g\\data\\variants.pack"), "C:\\m\\second.pack".to_owned(), "C:\\m\\first.pack".to_owned()]
    );
}

// ---- the handle and the catalog ------------------------------------------------------------------------------------

#[tokio::test]
async fn a_catalog_builds_from_the_disk_model_first_then_fully_and_opens_a_session_with_its_mods() {
    let w = world("uv-catalog");
    let env = FakeEnv::new(&w);
    env.say("unit_viewer_build", vec![build_answer(false, "", 0, false), build_answer(true, "SIG", 7, false)]);
    env.say("unit_viewer_catalog", vec![Ok(r#"{"groups":[],"statIcons":{}}"#.into())]);
    let mods = vec![a_mod("a.pack", 1.0, 5.0), a_mod("b.pack", 2.0, 6.0)];
    let uv = UnitViewer { state: &w.state, env: &env };
    let text = uv.catalog(mods.clone()).await;
    let answer = parse(&text);
    assert_eq!(answer["success"], true);
    let session = answer["sessionId"].as_str().unwrap().to_owned();
    assert_eq!(session.len(), 36);
    assert!(text.starts_with(&format!(r#"{{"success":true,"sessionId":"{session}","groups":[]"#)), "{text}");
    // The quick build asks no index; the full one resolves it once; the helper session resolves it again, after the build.
    assert_eq!(w.ops.order(), ["loc", "db", "loc", "index", "open", "prefixes", "select", "index", "open"]);
    let builds = env.calls_of("unit_viewer_build");
    assert_eq!(builds.len(), 2);
    assert_eq!(builds[0]["cacheOnly"], true);
    assert_eq!(builds[0]["vanillaPackIndex"], Value::Null);
    assert!(builds[1].get("cacheOnly").is_none());
    for build in &builds {
        assert_eq!(build["game"], "wh3");
        // The mods go in the reverse of the sorted order; a mod without a field leaves it out.
        assert_eq!(build["mods"][0]["path"], "b.pack");
        assert_eq!(build["mods"][1]["path"], "a.pack");
        assert!(build["modelCachePath"].as_str().unwrap().ends_with(&native("unit-viewer\\model-cache-wh3.bin")), "{build}");
        assert!(build["cachePath"].as_str().unwrap().ends_with(&native("unit-viewer\\core-cache-wh3.bin")));
    }
    assert_eq!(env.calls_of("unit_viewer_catalog"), vec![json!({ "signature": "SIG", "iconGeneration": 7 })]);
    // The session remembers the mods; the asset packs are the vanilla ones then the mods reversed.
    let kept = env.uv_session_mods(&session).expect("the session is open");
    assert_eq!(kept, mods);
    assert_eq!(w.state.feature.unit_viewer.current().unwrap().handle.icon_generation, 7);
}

#[tokio::test]
async fn a_disk_model_hit_does_no_index_work_and_a_good_handle_answers_without_building() {
    let w = world("uv-hit");
    let env = FakeEnv::new(&w);
    env.say("unit_viewer_build", vec![build_answer(true, "FROM-DISK", 3, false)]);
    env.say("unit_viewer_parts", vec![Ok(r#"{"units":{}}"#.into())]);
    let uv = UnitViewer { state: &w.state, env: &env };
    let mods = vec![a_mod("a.pack", 1.0, 5.0)];
    assert_eq!(uv.parts(mods.clone()).await, r#"{"success":true,"units":{}}"#);
    assert_eq!(w.ops.order(), ["loc"], "a hit on the quick build asks for no index and no DB cache");
    assert_eq!(uv.parts(mods.clone()).await, r#"{"success":true,"units":{}}"#);
    assert_eq!(env.calls_of("unit_viewer_build").len(), 1, "a good handle is returned untouched");
    assert_eq!(w.ops.order(), ["loc"]);
    // Other mods are another key: they build again.
    uv.parts(vec![a_mod("a.pack", 1.0, 6.0)]).await;
    assert_eq!(env.calls_of("unit_viewer_build").len(), 2);
}

#[tokio::test]
async fn a_model_the_backend_lost_is_rebuilt_once_and_the_call_repeated() {
    let w = world("uv-gone");
    let env = FakeEnv::new(&w);
    env.say("unit_viewer_build", vec![build_answer(true, "S1", 1, false), build_answer(true, "S2", 2, false)]);
    env.say("unit_viewer_parts", vec![gone("UNIT_VIEWER_MODEL_STALE"), Ok(r#"{"units":{"u":1}}"#.into())]);
    let uv = UnitViewer { state: &w.state, env: &env };
    let text = uv.parts(vec![a_mod("a.pack", 1.0, 5.0)]).await;
    assert_eq!(text, r#"{"success":true,"units":{"u":1}}"#);
    assert_eq!(env.calls_of("unit_viewer_build").len(), 2, "rebuilt once");
    let signatures: Vec<Value> = env.calls_of("unit_viewer_parts").iter().map(|args| args["signature"].clone()).collect();
    assert_eq!(signatures, vec![json!("S1"), json!("S2")]);
    // Gone again after the rebuild: the failure is the answer (no third try).
    env.say("unit_viewer_build", vec![build_answer(true, "S3", 3, false)]);
    env.say("unit_viewer_parts", vec![gone("UNIT_VIEWER_MODEL_MISSING")]);
    let failed = parse(&uv.parts(vec![a_mod("a.pack", 1.0, 5.0)]).await);
    assert_eq!(failed["success"], false);
    assert!(failed["error"].as_str().unwrap().contains("rebuilt for other mods"));
    // Any other failure is not retried.
    let before = env.calls_of("unit_viewer_build").len();
    env.say("unit_viewer_parts", vec![Err(CommandError::internal("disk"))]);
    assert_eq!(parse(&uv.parts(vec![a_mod("a.pack", 1.0, 5.0)]).await)["error"], "disk");
    assert_eq!(env.calls_of("unit_viewer_build").len(), before);
}

#[tokio::test]
async fn only_warhammer_3_has_a_unit_viewer() {
    let w = world("uv-game");
    let env = FakeEnv::new(&w);
    let uv = UnitViewer { state: &w.state, env: &env };
    set_game(&w.state, "wh2", &w.data(), &["db.pack"], Some("en"), false);
    assert_eq!(parse(&uv.parts(vec![]).await), json!({ "success": false, "error": "Unit Viewer is available only for Warhammer 3" }));
    set_game(&w.state, "wh3", "", &["db.pack"], Some("en"), false);
    assert_eq!(parse(&uv.catalog(vec![]).await), json!({ "success": false, "error": "Warhammer 3 data folder is not configured" }));
    assert!(env.calls.lock().unwrap().is_empty());
}

// ---- the scenarios of the TypeScript `featureInputCaptureIpc` that belonged to the Unit Viewer --------------------------

#[tokio::test]
async fn a_capture_stays_one_games_state_while_the_game_is_switched_in_every_await() {
    let w = world("uv-capture");
    let env = FakeEnv::new(&w);
    env.say("unit_viewer_build", vec![build_answer(false, "", 0, false), build_answer(true, "S1", 1, false)]);
    env.say("unit_viewer_parts", vec![Ok("{}".into())]);
    // The app switches games in the first thing the build awaits (the quick prepare), after the capture was taken.
    let (state, dir) = (w.state.clone(), w.dir.clone());
    let switched = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = switched.clone();
    w.ops.on(move |_| {
        if !flag.swap(true, std::sync::atomic::Ordering::SeqCst) {
            set_game(&state, "rome2", &dir.join("other-data").to_string_lossy(), &["other.pack", "local_fr.pack"], Some("fr"), true);
        }
    });
    let uv = UnitViewer { state: &w.state, env: &env };
    assert_eq!(uv.parts(vec![a_mod("original.pack", 1.0, 1.0)]).await, r#"{"success":true}"#);
    assert!(switched.load(std::sync::atomic::Ordering::SeqCst));
    let builds = env.calls_of("unit_viewer_build");
    assert_eq!(builds.len(), 2);
    let all = serde_json::to_string(&builds).unwrap();
    assert!(!all.contains("other-data") && !all.contains("rome2") && !all.contains("\"fr\""), "game B leaked into a build: {all}");
    for build in &builds {
        assert_eq!(build["game"], "wh3");
        assert_eq!(build["language"], "en");
        assert!(build["dbPackPath"].as_str().unwrap().contains("data-a"));
    }
    assert_eq!(builds[1]["vanillaPackIndex"]["identity"]["game"], "wh3");
    // The DB cache reader belongs to the current game: game A is no longer current, so the packs are read instead.
    assert!(builds[1].get("vanillaDbCachePath").is_none());
}

#[tokio::test]
async fn a_call_waiting_in_the_queue_keeps_the_capture_it_took_when_it_was_made() {
    let w = world("uv-queue");
    let env = FakeEnv::new(&w);
    env.say("unit_viewer_build", vec![build_answer(false, "", 0, false), build_answer(true, "S1", 1, false), build_answer(false, "", 0, false), build_answer(true, "S2", 2, false)]);
    env.say("unit_viewer_parts", vec![Ok("{}".into())]);
    let gate = Arc::new(tokio::sync::Notify::new());
    *env.hold_full.lock().unwrap() = Some(gate.clone());
    let uv = UnitViewer { state: &w.state, env: &env };
    let (first, second, _) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(uv.parts(vec![a_mod("first.pack", 1.0, 1.0)]), uv.parts(vec![a_mod("second.pack", 2.0, 2.0)]), async {
            while !env.entered.load(std::sync::atomic::Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
            // The second call was made (and captured game A) while the first holds the queue; now the game changes.
            w.switch_to_b();
            for _ in 0..20 {
                tokio::task::yield_now().await;
            }
            gate.notify_one();
        })
    })
    .await
    .expect("the queued calls never finished");
    assert_eq!((first.as_str(), second.as_str()), (r#"{"success":true}"#, r#"{"success":true}"#));
    let builds = env.calls_of("unit_viewer_build");
    assert_eq!(builds.len(), 4);
    let all = serde_json::to_string(&builds).unwrap();
    assert!(!all.contains("other-data") && !all.contains("rome2"), "game B leaked into a build: {all}");
    let full: Vec<&Value> = builds.iter().filter(|build| build.get("cacheOnly").is_none()).collect();
    assert_eq!(full.len(), 2);
    assert_eq!(full[0]["mods"][0]["path"], "first.pack");
    assert_eq!(full[1]["mods"][0]["path"], "second.pack", "each build got its own call's mods");
    assert!(full.iter().all(|build| build["game"] == "wh3"));
}

#[tokio::test]
async fn a_degraded_handle_only_makes_the_cheap_check_and_is_rebuilt_once_a_new_number_confirms_it() {
    let w = world("uv-degraded");
    *w.ops.confirmation.lock().unwrap() = None;
    let env = FakeEnv::new(&w);
    env.say(
        "unit_viewer_build",
        vec![build_answer(false, "", 0, false), build_answer(true, "S1", 1, true), build_answer(false, "", 0, false), build_answer(true, "S2", 2, false)],
    );
    env.say("unit_viewer_parts", vec![Ok("{}".into())]);
    let uv = UnitViewer { state: &w.state, env: &env };
    let mods = vec![a_mod("original.pack", 1.0, 1.0)];
    let full_builds = || env.calls_of("unit_viewer_build").iter().filter(|build| build.get("cacheOnly").is_none()).count();
    uv.parts(mods.clone()).await;
    assert_eq!(full_builds(), 1);
    assert!(w.state.feature.unit_viewer.current().unwrap().handle.degraded.degraded);
    // Not confirmed now: nothing to rebuild for, so the call reuses the handle after the check (stats only, no prepare).
    let before = w.ops.order().len();
    uv.parts(mods.clone()).await;
    assert_eq!(w.ops.order().len(), before, "no cache or index work for a reuse");
    assert_eq!(full_builds(), 1);
    // Another build confirms the index with a number this handle's build did not have.
    *w.ops.confirmation.lock().unwrap() = Some(5);
    let request = w.state.capture_index_request().unwrap();
    assert!(w.state.resolve_index(&w.ops_shared(), &request, true).await.confirmation.is_some());
    uv.parts(mods.clone()).await;
    assert_eq!(full_builds(), 2, "rebuilt once");
    uv.parts(mods).await;
    assert_eq!(full_builds(), 2);
    assert!(!w.state.feature.unit_viewer.current().unwrap().handle.degraded.degraded);
}

// ---- sessions ------------------------------------------------------------------------------------------------------

#[test]
fn two_unit_viewer_sessions_are_kept_with_their_mods_and_the_oldest_goes() {
    let sessions = UvHelperSessions::default();
    let open = |id: &str, path: &str| {
        let args = UnitViewerHelperSessionOpenArgs {
            session_id: id.into(),
            game: "wh3".into(),
            asset_pack_paths: vec![],
            vanilla_pack_names: vec![],
            data_folder: String::new(),
            vanilla_pack_index: None,
        };
        open_helper_session(&sessions, args, vec![a_mod(path, 1.0, 1.0)]).unwrap();
    };
    open("one", "1.pack");
    open("two", "2.pack");
    open("three", "3.pack");
    assert_eq!(sessions.ids(), ["two", "three"]);
    assert!(sessions.get("one").is_none(), "an evicted session has expired");
    assert_eq!(sessions.get("two").unwrap().enabled_mods[0].path, "2.pack");
}

#[tokio::test]
async fn details_rebuild_a_lost_model_from_the_session_mods_and_hand_out_session_urls() {
    let w = world("uv-details");
    w.state.txn(|tx| tx.inner.facts.as_mut().unwrap().asset_url_base = "http://whmm.localhost/".into());
    let env = FakeEnv::new(&w);
    env.say("unit_viewer_build", vec![build_answer(true, "S1", 1, false)]);
    env.say("unit_viewer_catalog", vec![Ok("{}".into())]);
    let uv = UnitViewer { state: &w.state, env: &env };
    let mods = vec![a_mod("a.pack", 1.0, 5.0)];
    let session = parse(&uv.catalog(mods.clone()).await)["sessionId"].as_str().unwrap().to_owned();
    // The backend lost the model: the first details call says so, the repeat works.
    env.say("unit_viewer_details", vec![gone("UNIT_VIEWER_MODEL_MISSING"), Ok(r#"{"unit":{"zeta":1,"alpha":[1,2]},"iconPaths":["ui\\a.png","ui\\b.png","ui\\gone.png"]}"#.into())]);
    env.say("unit_viewer_assets_resolve", vec![Ok(r#"{"resolved":["ui\\a.png","ui\\b.png"],"expired":false}"#.into())]);
    let text = uv.details(&session, "u1").await;
    assert_eq!(
        text,
        format!(
            r#"{{"success":true,"unit":{{"zeta":1,"alpha":[1,2]}},"icons":{{"ui\\a.png":"http://whmm.localhost/unit-asset/{session}/ui%5Ca.png","ui\\b.png":"http://whmm.localhost/unit-asset/{session}/ui%5Cb.png"}}}}"#
        ),
        "the unit text is spliced untouched (key order kept) and the icons keep the resolve order"
    );
    assert_eq!(env.calls_of("unit_viewer_build").len(), 2, "rebuilt from the mods the catalog was built for");
    assert_eq!(env.calls_of("unit_viewer_build")[1]["mods"][0]["path"], "a.pack");
    assert_eq!(env.calls_of("unit_viewer_assets_resolve")[0]["warm"], false);
    // An unknown unit, an unknown session and a session that expired while resolving.
    env.say("unit_viewer_details", vec![Ok("null".into())]);
    assert_eq!(parse(&uv.details(&session, "nope").await), json!({ "success": false, "error": "Unit nope was not found" }));
    assert_eq!(parse(&uv.details("unknown", "u1").await), json!({ "success": false, "error": EXPIRED }));
    env.say("unit_viewer_details", vec![Ok(r#"{"unit":{},"iconPaths":[]}"#.into())]);
    env.say("unit_viewer_assets_resolve", vec![Ok(r#"{"resolved":[],"expired":true}"#.into())]);
    assert_eq!(parse(&uv.details(&session, "u1").await), json!({ "success": false, "error": EXPIRED }));
}

#[tokio::test]
async fn mod_variants_load_the_tables_once_asked_and_answer_like_details() {
    let w = world("uv-variants");
    let env = FakeEnv::new(&w);
    let uv = UnitViewer { state: &w.state, env: &env };
    env.say("unit_viewer_build", vec![build_answer(true, "S1", 1, false)]);
    env.say("unit_viewer_catalog", vec![Ok("{}".into())]);
    let mods = vec![a_mod("a.pack", 1.0, 5.0), a_mod("b.pack", 2.0, 5.0)];
    let session = parse(&uv.catalog(mods).await)["sessionId"].as_str().unwrap().to_owned();
    env.say("unit_viewer_mod_variants", vec![
        gone("UNIT_VIEWER_VARIANTS_MISSING"),
        Ok(r#"{"json":{"vanilla":{"constants":{}},"mods":[]},"iconPaths":["ui\\a.png"]}"#.into()),
    ]);
    env.say("unit_viewer_assets_resolve", vec![Ok(r#"{"resolved":["ui\\a.png"],"expired":false}"#.into())]);
    let url = whmm_features::asset_url::unit_asset_url_with(&w.state.asset_url_base(), &session, "ui\\a.png");
    assert_eq!(
        parse(&uv.mod_variants(&session, "u1").await),
        json!({ "success": true, "vanilla": { "constants": {} }, "mods": [], "icons": { "ui\\a.png": url } })
    );
    let calls = env.calls_of("unit_viewer_mod_variants");
    assert_eq!(calls[0]["build"], Value::Null);
    let paths: Vec<&str> = calls[1]["build"].as_array().unwrap().iter().map(|m| m["path"].as_str().unwrap()).collect();
    assert_eq!(paths, ["b.pack", "a.pack"], "the build order: the first sorted mod is applied last");
    env.say("unit_viewer_mod_variants", vec![Ok("null".into())]);
    assert_eq!(parse(&uv.mod_variants(&session, "nope").await), json!({ "success": false, "error": "Unit nope was not found" }));
    assert_eq!(parse(&uv.mod_variants("unknown", "u1").await), json!({ "success": false, "error": EXPIRED }));
}

#[tokio::test]
async fn details_urls_follow_the_asset_url_base_of_the_shell() {
    let w = world("uv-base");
    let electron = w.state.asset_url_base();
    let tauri = "http://whmm.localhost";
    assert_eq!(whmm_features::asset_url::unit_asset_url_with(&electron, "session", "unit\\icon.png"), "whmm://unit-asset/session/unit%5Cicon.png");
    assert_eq!(whmm_features::asset_url::unit_asset_url_with(tauri, "session", "unit\\icon.png"), "http://whmm.localhost/unit-asset/session/unit%5Cicon.png");
    assert_eq!(w.state.asset_url_base(), "");
}

#[tokio::test]
async fn prewarm_dedupes_and_answers_the_expired_strings() {
    let w = world("uv-prewarm");
    let env = FakeEnv::new(&w);
    let uv = UnitViewer { state: &w.state, env: &env };
    assert_eq!(parse(&uv.prewarm("unknown", vec!["a".into()]).await), json!({ "success": false, "error": EXPIRED }));
    env.say("unit_viewer_build", vec![build_answer(true, "S1", 1, false)]);
    env.say("unit_viewer_catalog", vec![Ok("{}".into())]);
    let session = parse(&uv.catalog(vec![a_mod("a.pack", 1.0, 5.0)]).await)["sessionId"].as_str().unwrap().to_owned();
    env.say("unit_viewer_assets_resolve", vec![Ok(r#"{"resolved":["a","b"],"expired":false}"#.into())]);
    assert_eq!(uv.prewarm(&session, vec!["a".into(), "b".into(), "a".into()]).await, r#"{"success":true,"resolved":["a","b"]}"#);
    let asked = env.calls_of("unit_viewer_assets_resolve");
    assert_eq!(asked[0], json!({ "sessionId": session, "paths": ["a", "b"], "warm": true }));
    env.say("unit_viewer_assets_resolve", vec![Ok(r#"{"resolved":[],"expired":true}"#.into())]);
    assert_eq!(parse(&uv.prewarm(&session, vec!["a".into()]).await)["error"], EXPIRED);
    env.say("unit_viewer_assets_resolve", vec![Err(CommandError::internal("pack gone"))]);
    assert_eq!(parse(&uv.prewarm(&session, vec!["a".into()]).await)["error"], "pack gone");
}

#[tokio::test]
async fn the_helpers_forward_the_backend_and_keep_the_handlers_fallbacks() {
    let w = world("uv-helpers");
    let env = FakeEnv::new(&w);
    let uv = UnitViewer { state: &w.state, env: &env };
    env.say("unit_viewer_bin_clips", vec![Ok(r#"{"success":true,"clips":["a"],"standingClip":"a","fragmentPath":"f"}"#.into())]);
    assert_eq!(uv.bin_clips("s", "table", json!("ground")).await, r#"{"success":true,"clips":["a"],"standingClip":"a","fragmentPath":"f"}"#);
    assert_eq!(env.calls_of("unit_viewer_bin_clips")[0], json!({ "sessionId": "s", "tableName": "table", "profile": "ground" }));
    env.say("unit_viewer_bin_clips", vec![Ok(r#"{"success":false,"error":""}"#.into())]);
    assert_eq!(parse(&uv.bin_clips("s", "table", json!("ground")).await)["error"], "Failed to read animation table");
    env.say("unit_viewer_skeleton_anim", vec![Ok(r#"{"success":false,"error":"Unit Viewer session expired"}"#.into())]);
    assert_eq!(parse(&uv.skeleton_anim("s", "x.anim").await)["error"], EXPIRED);
    env.say("unit_viewer_skeleton_anim", vec![Err(CommandError::internal("bad"))]);
    assert_eq!(parse(&uv.skeleton_anim("s", "x.anim").await)["error"], "bad");
    env.say("unit_viewer_vmd_catalog", vec![Ok(r#"{"success":true,"catalog":{}}"#.into())]);
    assert_eq!(uv.vmd_catalog("s", "p").await, r#"{"success":true,"catalog":{}}"#);
    env.say("unit_viewer_vmd_catalog", vec![Ok(r#"{"success":false}"#.into())]);
    assert_eq!(parse(&uv.vmd_catalog("s", "p").await)["error"], "Failed to resolve unit appearances");
}

// ---- Visuals -------------------------------------------------------------------------------------------------------

#[test]
fn the_visuals_session_id_is_stable_for_the_same_mod_set_and_differs_with_every_input() {
    let paths = |list: &[&str]| list.iter().map(|path| (*path).to_owned()).collect::<Vec<_>>();
    let id = visuals_session_id("wh3", "en", &paths(&["b.pack", "a.pack"]));
    assert!(id.starts_with("visuals_") && id.len() == 8 + 64, "{id}");
    assert_eq!(id, visuals_session_id("wh3", "en", &paths(&["a.pack", "b.pack"])), "the order of the mods does not matter");
    for other in [
        visuals_session_id("wh2", "en", &paths(&["a.pack", "b.pack"])),
        visuals_session_id("wh3", "fr", &paths(&["a.pack", "b.pack"])),
        visuals_session_id("wh3", "en", &paths(&["a.pack"])),
    ] {
        assert_ne!(other, id);
    }
    // JavaScript sorts by UTF-16 code unit: an astral character sorts before U+FF61, unlike its UTF-8 bytes.
    let astral = "\u{1F600}.pack";
    let halfwidth = "\u{FF61}.pack";
    assert_eq!(visuals_session_id("wh3", "en", &paths(&[halfwidth, astral])), visuals_session_id("wh3", "en", &paths(&[astral, halfwidth])));
    let canonical = json!({ "enabledModPaths": [astral, halfwidth], "game": "wh3", "language": "en" }).to_string();
    assert_eq!(id_of(&canonical), visuals_session_id("wh3", "en", &paths(&[halfwidth, astral])));
}

fn id_of(canonical: &str) -> String {
    format!("visuals_{}", whmm_core::sha256::sha256_hex(canonical.as_bytes()))
}

#[test]
fn a_mods_label_is_its_trimmed_human_name_or_its_file_name_without_pack() {
    let mod_with = |path: &str, human: Option<&str>| ModArg { path: path.into(), name: None, human_name: human.map(String::from), load_order: None, last_changed_local: None };
    assert_eq!(mod_label(&mod_with("C:\\m\\a.pack", Some("  Nice Mod  "))), "Nice Mod");
    assert_eq!(mod_label(&mod_with("C:\\m\\a.pack", Some("   "))), "a");
    assert_eq!(mod_label(&mod_with("C:\\m\\Big.PACK", None)), "Big");
    assert_eq!(mod_label(&mod_with("C:\\m\\readme", None)), "readme");
}

#[test]
fn the_visuals_pack_lists_are_the_existing_variants_in_collator_order_then_data_pack() {
    let names: Vec<String> = ["data.pack", "variants2.pack", "Variants.pack", "variants_b.pack", "other.pack"].map(String::from).to_vec();
    let exists = |path: &str| !path.ends_with("variants_b.pack");
    let (vanilla, mods) = pack_lists("C:\\d", &names, &[a_mod("m1.pack", 1.0, 1.0), a_mod("m2.pack", 2.0, 1.0)], exists);
    assert_eq!(vanilla, ["C:\\d\\Variants.pack", "C:\\d\\variants2.pack", "C:\\d\\data.pack"].map(native));
    assert_eq!(mods, ["m1.pack", "m2.pack"]);
    let (vanilla, _) = pack_lists("C:\\d", &names, &[], |_| false);
    assert!(vanilla.is_empty());
}

#[tokio::test]
async fn the_units_data_errors_are_the_handlers_texts() {
    let w = world("vis-errors");
    let env = FakeEnv::new(&w);
    let visuals = Visuals { state: &w.state, env: &env };
    set_game(&w.state, "wh3", "", &["db.pack"], Some("en"), false);
    assert_eq!(parse(&visuals.units_data(vec![]).await), json!({ "success": false, "error": "Data folder is not configured for the current game" }));
    set_game(&w.state, "wh3", &w.data(), &["db.pack"], Some("en"), false);
    // No localisation pack in the manifest: the loc cache cannot be built.
    *w.ops.loc_path.lock().unwrap() = false;
    assert_eq!(
        parse(&visuals.units_data(vec![]).await),
        json!({ "success": false, "error": "The vanilla localisation cache could not be built for the visuals tab" })
    );
    assert!(env.calls.lock().unwrap().is_empty(), "nothing is asked of the backend");
}

#[tokio::test]
async fn the_units_data_builds_the_list_from_the_caches_and_opens_the_session_with_prefill() {
    let w = world("vis-units");
    let env = FakeEnv::new(&w);
    env.say("visuals_units", vec![Ok(r#"{"units":[{"unitKey":"u"}]}"#.into())]);
    env.say("visuals_session_open", vec![Ok(r#"{"success":true,"prefilled":false}"#.into())]);
    let visuals = Visuals { state: &w.state, env: &env };
    let mods = vec![
        ModArg { path: "C:\\m\\one.pack".into(), name: None, human_name: Some(" One ".into()), load_order: None, last_changed_local: None },
        a_mod("C:\\m\\two.pack", 2.0, 1.0),
    ];
    let text = visuals.units_data(mods).await;
    let session = visuals_session_id("wh3", "en", &["C:\\m\\one.pack".to_owned(), "C:\\m\\two.pack".to_owned()]);
    assert_eq!(text, format!(r#"{{"success":true,"sessionId":"{session}","units":[{{"unitKey":"u"}}]}}"#));
    let units = &env.calls_of("visuals_units")[0];
    assert_eq!(units["game"], "wh3");
    assert_eq!(units["mods"], json!([{ "path": "C:\\m\\one.pack", "label": "One" }, { "path": "C:\\m\\two.pack", "label": "two" }]));
    assert!(units["cachePath"].as_str().unwrap().ends_with(&native("visuals\\units-cache-wh3.bin")));
    assert!(units["vanillaDbCachePath"].as_str().unwrap().ends_with("vanilla-db-cache-wh3.bin"));
    assert!(units["vanillaLocCachePath"].as_str().unwrap().ends_with("vanilla-loc-cache-wh3.bin"));
    assert!(units["dbPackPath"].as_str().unwrap().ends_with(&native("data-a\\db.pack")));
    let open = &env.calls_of("visuals_session_open")[0];
    assert_eq!(open["sessionId"], json!(session));
    assert_eq!(open["prefill"], true);
    assert_eq!(open["modPackPaths"], json!(["C:\\m\\one.pack", "C:\\m\\two.pack"]));
    assert!(open["cachePath"].as_str().unwrap().ends_with(&native("visuals\\files-cache-wh3.bin")));
}

#[tokio::test]
async fn search_forwards_a_success_logs_the_diagnostics_once_per_session_and_a_reset_forgets_them() {
    let w = world("vis-search");
    let env = FakeEnv::new(&w);
    env.say("visuals_search", vec![Ok(r#"{"success":true,"total":0,"results":[]}"#.into())]);
    env.say("visuals_session_diagnostics", vec![Ok(r#"{"success":true,"diagnostics":["skipped x"]}"#.into())]);
    let visuals = Visuals { state: &w.state, env: &env };
    assert_eq!(visuals.search("s", "q", None, None).await, r#"{"success":true,"total":0,"results":[]}"#);
    assert_eq!(env.calls_of("visuals_search")[0], json!({ "sessionId": "s", "query": "q", "offset": 0, "limit": 1000 }));
    // What the renderer sent goes through as it came (numeric strings and nulls included).
    visuals.search("s", "q", Some(json!("5")), Some(Value::Null)).await;
    assert_eq!(env.calls_of("visuals_search")[1], json!({ "sessionId": "s", "query": "q", "offset": "5" }));
    assert_eq!(env.calls_of("visuals_session_diagnostics").len(), 1, "once per session");
    w.state.feature.reset_sessions();
    visuals.search("s", "q", None, None).await;
    assert_eq!(env.calls_of("visuals_session_diagnostics").len(), 2, "a game switch that reset the sessions asks again");
    env.say("visuals_search", vec![Ok(r#"{"success":false,"error":"Visuals session expired or missing"}"#.into())]);
    assert_eq!(parse(&visuals.search("other", "", None, None).await), json!({ "success": false, "error": "Visuals session expired or missing" }));
    assert_eq!(env.calls_of("visuals_session_diagnostics").len(), 2, "a failure logs nothing");
    env.say("visuals_search", vec![Err(CommandError::internal("pack unreadable"))]);
    assert_eq!(parse(&visuals.search("s", "", None, None).await)["error"], "pack unreadable");
}

#[tokio::test]
async fn read_vmd_extract_and_the_catalog_keep_the_handlers_shapes_and_defaults() {
    let w = world("vis-others");
    let env = FakeEnv::new(&w);
    let visuals = Visuals { state: &w.state, env: &env };
    env.say("visuals_read_vmd", vec![Ok(r#"{"success":true,"text":"<x/>","resolved":{"packPath":"p","fileName":"f"}}"#.into())]);
    assert_eq!(visuals.read_vmd("s", "f").await, r#"{"success":true,"text":"<x/>","resolved":{"packPath":"p","fileName":"f"}}"#);
    env.say("visuals_read_vmd", vec![Ok(r#"{"success":false}"#.into())]);
    assert_eq!(parse(&visuals.read_vmd("s", "f").await)["error"], "Failed to read variantmeshdefinition");
    env.say("visuals_vmd_catalog", vec![Ok(r#"{"success":false}"#.into())]);
    assert_eq!(parse(&visuals.vmd_catalog("s", "p").await)["error"], "Failed to resolve Visuals appearances");
    env.say("visuals_extract", vec![Ok(r#"{"success":true,"writtenCount":2,"skipped":[{"name":"a","reason":"b"}]}"#.into())]);
    let args = ExtractArgs {
        session_id: "s".into(),
        output_directory: Some("C:\\out".into()),
        file_paths: Some(json!(["a"])),
        preserve_folders: None,
        preferred_pack_path: None,
        exclude_common_textures: None,
        recursive: None,
    };
    assert_eq!(visuals.extract(args.clone()).await, r#"{"success":true,"writtenCount":2,"skipped":[{"name":"a","reason":"b"}]}"#);
    let sent = &env.calls_of("visuals_extract")[0];
    assert_eq!((&sent["preserveFolders"], &sent["excludeCommonTextures"], &sent["recursive"]), (&json!(true), &json!(false), &json!(false)));
    env.say("visuals_extract", vec![Ok(r#"{"success":false,"error":"No output directory selected"}"#.into())]);
    assert_eq!(visuals.extract(args.clone()).await, r#"{"success":false,"writtenCount":0,"skipped":[],"error":"No output directory selected"}"#);
    env.say("visuals_extract", vec![Err(CommandError::internal("boom"))]);
    assert_eq!(visuals.extract(args).await, r#"{"success":false,"writtenCount":0,"skipped":[],"error":"boom"}"#);
    env.say("asset_editor_open", vec![Ok(r#"{"success":true,"resolved":{"packPath":"p","fileName":"f"}}"#.into())]);
    assert_eq!(visuals.open_in_asset_editor("s", "f", "new", None).await, r#"{"success":true,"resolved":{"packPath":"p","fileName":"f"}}"#);
}

// ---- resets --------------------------------------------------------------------------------------------------------

#[tokio::test]
async fn closing_the_handles_drops_the_unit_viewer_handle_and_the_icons() {
    let w = world("uv-close");
    let env = FakeEnv::new(&w);
    env.say("unit_viewer_build", vec![build_answer(true, "S1", 1, false)]);
    env.say("unit_viewer_parts", vec![Ok("{}".into())]);
    let uv = UnitViewer { state: &w.state, env: &env };
    uv.parts(vec![a_mod("a.pack", 1.0, 5.0)]).await;
    w.state.feature.icons.register([("ui\\a.png".to_owned(), vec![1, 2, 3].into(), "image/png".to_owned())]);
    assert!(w.state.feature.unit_viewer.current().is_some());
    assert!(w.state.feature.icons.get("ui\\a.png").is_some());
    let generation = w.state.feature.icons.generation();
    w.state.feature.close_handles();
    assert!(w.state.feature.unit_viewer.current().is_none(), "the handle goes on every game switch, like Buildings and Ancillaries");
    assert!(w.state.feature.icons.get("ui\\a.png").is_none(), "every registered icon belongs to the game being left");
    assert!(w.state.feature.icons.generation() > generation);
    // The next call builds again.
    uv.parts(vec![a_mod("a.pack", 1.0, 5.0)]).await;
    assert_eq!(env.calls_of("unit_viewer_build").len(), 2);
}

// ---- T3d: Buildings, Ancillaries and the campaign map on the same host -------------------------------------------------

fn events_of(w: &World, channel: &str) -> Vec<String> {
    w.recorder.0.lock().unwrap().iter().filter(|(kind, name, _)| kind == "window:main" && name == channel).map(|(_, _, json)| json.clone()).collect()
}

fn ready_world(tag: &str) -> World {
    let w = world(tag);
    w.state.send_api_exists().unwrap();
    w.recorder.0.lock().unwrap().clear();
    w
}

#[tokio::test]
async fn the_buildings_build_asks_the_finished_model_first_then_builds_with_the_reversed_mods_and_the_startpos_cache() {
    let w = world("bld-args");
    let env = FakeEnv::new(&w);
    env.say("buildings_build", vec![build_answer(false, "", 0, false), build_answer(true, "SIG", 4, false)]);
    env.say("buildings_region_view", vec![Ok(r#"{"view":{}}"#.into())]);
    let buildings = Buildings { state: &w.state, env: &env };
    let text = buildings.region_view(vec![a_mod("a.pack", 1.0, 5.0), a_mod("b.pack", 2.0, 6.0)], json!({ "campaign": "c" }), None).await;
    assert_eq!(text, r#"{"success":true,"view":{}}"#);
    let builds = env.calls_of("buildings_build");
    assert_eq!(builds.len(), 2);
    assert_eq!(builds[0]["cacheOnly"], true);
    assert!(builds[1].get("cacheOnly").is_none(), "only the quick build says cacheOnly");
    // The frame pack is part of the signature: the quick lookup carries the pack list (the full build too).
    assert!(!builds[0]["vanillaPackPaths"].as_array().unwrap().is_empty(), "{}", builds[0]);
    assert_eq!(builds[0]["vanillaPackIndex"], Value::Null);
    for build in &builds {
        assert_eq!(build["mods"][0]["path"], "b.pack", "the reverse of the sorted order");
        assert_eq!(build["mods"][1]["path"], "a.pack");
        assert_eq!(build["dataFolder"], w.data());
        assert!(build["modelCachePath"].as_str().unwrap().ends_with(&native("buildings\\model-cache-wh3.bin")), "{build}");
        assert!(build["startposSlotTemplateCachePath"].as_str().unwrap().ends_with(&native("\\startpos-slot-templates.bin")), "{build}");
    }
    assert_eq!(env.calls_of("buildings_region_view"), vec![json!({ "query": { "campaign": "c", "region": "" }, "signature": "SIG", "iconGeneration": 4 })]);
}

#[tokio::test]
async fn pending_rows_reach_every_buildings_and_ancillaries_query_and_stay_out_when_there_are_none() {
    let w = world("pending-rows");
    let env = FakeEnv::new(&w);
    env.say("buildings_build", vec![build_answer(true, "SIG", 1, false)]);
    env.say("buildings_cai_rows", vec![Ok(r#"{"rowsByTable":{}}"#.into())]);
    env.say("ancillaries_build", vec![build_answer(true, "ASIG", 1, false)]);
    env.say("ancillaries_detail", vec![Ok(r#"{"detail":null}"#.into())]);
    let rows = json!({ "building_levels_tables": [{ "id": "r", "values": {}, "origin": "new" }] });
    let buildings_rows = || -> BuildingsPendingRows { serde_json::from_value(rows.clone()).unwrap() };
    let ancillary_rows = || -> AncillariesPendingRows { serde_json::from_value(rows.clone()).unwrap() };
    let buildings = Buildings { state: &w.state, env: &env };
    let mods = vec![a_mod("a.pack", 1.0, 5.0)];
    assert_eq!(buildings.cai_rows(mods.clone(), "chain", Some(buildings_rows())).await, r#"{"success":true,"rowsByTable":{}}"#);
    buildings.cai_rows(mods.clone(), "chain", None).await;
    let calls = env.calls_of("buildings_cai_rows");
    assert_eq!(calls[0], json!({ "chainKey": "chain", "signature": "SIG", "pendingRows": rows }));
    assert!(calls[1].get("pendingRows").is_none(), "{}", calls[1]);
    let anc = Ancillaries { state: &w.state, env: &env };
    anc.detail(mods, "k", Some(ancillary_rows())).await;
    assert_eq!(env.calls_of("ancillaries_detail")[0]["pendingRows"], rows);
    // The Ancillaries lookup is `cacheOnly` too but needs no pack list; its model cache sits in the ancillaries folder.
    let build = &env.calls_of("ancillaries_build")[0];
    assert_eq!(build["cacheOnly"], true);
    assert!(build["modelCachePath"].as_str().unwrap().ends_with(&native("ancillaries\\model-cache-wh3.bin")), "{build}");
}

#[tokio::test]
async fn the_rebuild_event_is_true_before_a_full_build_and_false_after_it_even_when_it_fails() {
    let w = ready_world("bld-event");
    let env = FakeEnv::new(&w);
    env.say("buildings_region_view", vec![Ok("{}".into())]);
    let buildings = Buildings { state: &w.state, env: &env };
    // A finished model on disk: no event.
    env.say("buildings_build", vec![build_answer(true, "DISK", 1, false)]);
    buildings.region_view(vec![a_mod("a.pack", 1.0, 1.0)], json!({}), None).await;
    assert!(events_of(&w, "buildingsDataRebuild").is_empty());
    // A full build: true, then false.
    env.say("buildings_build", vec![build_answer(false, "", 0, false), build_answer(true, "FULL", 2, false)]);
    buildings.region_view(vec![a_mod("a.pack", 1.0, 2.0)], json!({}), None).await;
    assert_eq!(events_of(&w, "buildingsDataRebuild"), ["true", "false"]);
    // A failing full build still ends with false.
    w.recorder.0.lock().unwrap().clear();
    env.say("buildings_build", vec![build_answer(false, "", 0, false), Err(CommandError::internal("build failed"))]);
    let text = buildings.region_view(vec![a_mod("a.pack", 1.0, 3.0)], json!({}), None).await;
    assert_eq!(parse(&text), json!({ "success": false, "error": "build failed" }));
    assert_eq!(events_of(&w, "buildingsDataRebuild"), ["true", "false"]);
    // A failing prepare (before the full build) sends no event at all: the event wraps only the full build.
    w.recorder.0.lock().unwrap().clear();
    *w.ops.db_error.lock().unwrap() = true;
    env.say("buildings_build", vec![build_answer(false, "", 0, false)]);
    let text = buildings.region_view(vec![a_mod("a.pack", 1.0, 4.0)], json!({}), None).await;
    assert_eq!(parse(&text), json!({ "success": false, "error": "db cache failed" }));
    assert!(events_of(&w, "buildingsDataRebuild").is_empty());
}

#[tokio::test]
async fn a_buildings_model_the_backend_lost_is_rebuilt_once_and_other_failures_are_not_retried() {
    let w = world("bld-gone");
    let env = FakeEnv::new(&w);
    env.say("buildings_build", vec![build_answer(true, "S1", 1, false), build_answer(true, "S2", 2, false)]);
    env.say("buildings_cai_rows", vec![gone("BUILDINGS_MODEL_STALE"), Ok(r#"{"rowsByTable":{"t":1}}"#.into())]);
    let buildings = Buildings { state: &w.state, env: &env };
    let mods = vec![a_mod("a.pack", 1.0, 5.0)];
    assert_eq!(buildings.cai_rows(mods.clone(), "c", None).await, r#"{"success":true,"rowsByTable":{"t":1}}"#);
    assert_eq!(env.calls_of("buildings_build").len(), 2);
    let signatures: Vec<Value> = env.calls_of("buildings_cai_rows").iter().map(|args| args["signature"].clone()).collect();
    assert_eq!(signatures, vec![json!("S1"), json!("S2")]);
    let before = env.calls_of("buildings_build").len();
    env.say("buildings_cai_rows", vec![Err(CommandError::internal("disk"))]);
    assert_eq!(parse(&buildings.cai_rows(mods.clone(), "c", None).await)["error"], "disk");
    env.say("buildings_cai_rows", vec![Err(CommandError::new("ANCILLARIES_MODEL_STALE", "not this feature"))]);
    assert_eq!(parse(&buildings.cai_rows(mods, "c", None).await)["success"], false);
    assert_eq!(env.calls_of("buildings_build").len(), before, "only the two Buildings codes rebuild");
}

#[tokio::test]
async fn the_catalog_text_starts_with_the_three_main_fields_in_order_then_the_backends_fields() {
    let w = world("bld-catalog");
    let env = FakeEnv::new(&w);
    w.state.txn(|tx| tx.set("moddersPrefix", "mp_".into()));
    env.say("buildings_build", vec![build_answer(true, "SIG", 1, false)]);
    env.say("buildings_catalog", vec![Ok(r#"{"regions":[],"x":1}"#.into())]);
    env.say("table_schemas", vec![Ok(r#"{"schemas":{}}"#.into())]);
    let buildings = Buildings { state: &w.state, env: &env };
    let text = buildings.catalog(vec![a_mod("a.pack", 1.0, 5.0)], None).await;
    let db_pack = serde_json::to_string(&crate::app::folders::node_join(&[&w.data(), "db.pack"])).unwrap();
    assert_eq!(text, format!(r#"{{"success":true,"catalog":{{"dbPackPath":{db_pack},"tableSchemas":{{}},"moddersPrefix":"mp_","regions":[],"x":1}}}}"#));
    // A failing backend answer is the failure text, without the catalog wrapper.
    env.say("buildings_catalog", vec![Err(CommandError::internal("no catalog"))]);
    assert_eq!(buildings.catalog(vec![a_mod("a.pack", 1.0, 5.0)], None).await, r#"{"success":false,"error":"no catalog"}"#);
}

#[tokio::test]
async fn the_map_uses_the_buildings_capture_and_handle_and_keeps_that_games_state_through_a_game_switch() {
    let w = world("map-capture");
    let env = FakeEnv::new(&w);
    env.say("buildings_build", vec![build_answer(false, "", 0, false), Ok(json!({ "ready": true, "signature": "BS", "iconGeneration": 6, "degraded": false, "diplomacyIcons": [{ "key": "war", "path": "ui/war.png" }, { "key": "peace", "path": "ui/peace.png" }] }).to_string())]);
    env.say("esf_map", vec![Ok(r#"{"payloadJson":"{\"regions\":[]}"}"#.into())]);
    let (state, dir) = (w.state.clone(), w.dir.clone());
    let switched = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = switched.clone();
    w.ops.on(move |_| {
        if !flag.swap(true, std::sync::atomic::Ordering::SeqCst) {
            set_game(&state, "rome2", &dir.join("other-data").to_string_lossy(), &["other.pack", "local_fr.pack"], Some("fr"), true);
        }
    });
    let buildings = Buildings { state: &w.state, env: &env };
    let text = buildings.esf_map(vec![a_mod("a.pack", 1.0, 5.0)], Some(String::new())).await;
    assert_eq!(text, r#"{"success":true,"map":{"regions":[]}}"#);
    assert!(switched.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(env.calls_of("buildings_build").len(), 2, "the map builds the Buildings model once, under its own capture");
    let call = &env.calls_of("esf_map")[0];
    let all = serde_json::to_string(call).unwrap();
    assert!(!all.contains("other-data") && !all.contains("rome2") && !all.contains("\"fr\""), "game B leaked into the map: {all}");
    assert_eq!(call["buildingsSignature"], "BS");
    assert_eq!(call["iconGeneration"], 6);
    assert_eq!(call["build"]["vanillaPackIndex"]["identity"]["game"], "wh3");
    assert_eq!(call["build"]["mods"], json!([{ "path": "a.pack" }]));
    assert_eq!(call["build"]["campaign"], Value::Null, "an empty campaign name is no campaign");
    let urls = call["diplomacyIconUrls"].as_array().unwrap();
    assert_eq!(urls.iter().map(|icon| icon["key"].as_str().unwrap()).collect::<Vec<_>>(), ["war", "peace"], "the order the handle has");
    assert_eq!(urls[0]["url"], whmm_features::asset_url::icon_asset_url(6, "ui/war.png"));
    assert!(call["cachePath"].as_str().unwrap().ends_with(&native("\\esf-map-payload-cache.bin")));
    assert!(call["imageDir"].as_str().unwrap().ends_with(&native("\\esf-map-images")));
    // The Buildings tab afterwards finds the handle the map built (same key): no second build.
    env.say("buildings_region_view", vec![Ok("{}".into())]);
    buildings.region_view(vec![a_mod("a.pack", 1.0, 5.0)], json!({}), None).await;
}

#[tokio::test]
async fn the_map_rebuilds_a_lost_model_once_and_fails_when_the_game_is_not_warhammer_3() {
    let w = world("map-gone");
    let env = FakeEnv::new(&w);
    env.say("buildings_build", vec![build_answer(true, "S1", 1, false), build_answer(true, "S2", 2, false)]);
    env.say("esf_map", vec![gone("BUILDINGS_MODEL_MISSING"), Ok(r#"{"payloadJson":"{}"}"#.into())]);
    let buildings = Buildings { state: &w.state, env: &env };
    assert_eq!(buildings.esf_map(vec![a_mod("a.pack", 1.0, 5.0)], Some("camp".into())).await, r#"{"success":true,"map":{}}"#);
    let calls = env.calls_of("esf_map");
    assert_eq!(calls.iter().map(|c| c["buildingsSignature"].clone()).collect::<Vec<_>>(), vec![json!("S1"), json!("S2")]);
    assert_eq!(calls[1]["build"]["campaign"], "camp");
    set_game(&w.state, "wh2", &w.data(), &["db.pack"], Some("en"), false);
    assert_eq!(parse(&buildings.esf_map(vec![], None).await), json!({ "success": false, "error": "Buildings are available only for Warhammer 3" }));
}

#[tokio::test]
async fn closing_the_handles_drops_the_buildings_and_ancillaries_handles_and_their_next_use_rebuilds() {
    let w = world("bld-anc-close");
    let env = FakeEnv::new(&w);
    env.say("buildings_build", vec![build_answer(true, "B", 1, false)]);
    env.say("ancillaries_build", vec![build_answer(true, "A", 1, false)]);
    env.say("buildings_cai_rows", vec![Ok("{}".into())]);
    env.say("ancillaries_detail", vec![Ok(r#"{"detail":null}"#.into())]);
    let (buildings, anc) = (Buildings { state: &w.state, env: &env }, Ancillaries { state: &w.state, env: &env });
    let mods = vec![a_mod("a.pack", 1.0, 5.0)];
    buildings.cai_rows(mods.clone(), "c", None).await;
    anc.detail(mods.clone(), "k", None).await;
    assert!(w.state.feature.buildings.current().is_some() && w.state.feature.ancillaries.current().is_some());
    w.state.feature.close_handles();
    assert!(w.state.feature.buildings.current().is_none() && w.state.feature.ancillaries.current().is_none());
    buildings.cai_rows(mods.clone(), "c", None).await;
    anc.detail(mods, "k", None).await;
    assert_eq!((env.calls_of("buildings_build").len(), env.calls_of("ancillaries_build").len()), (2, 2));
}

#[tokio::test]
async fn a_buildings_handle_with_an_unconfirmed_index_is_checked_cheaply_and_rebuilt_once_a_new_number_confirms_it() {
    let w = world("bld-degraded");
    *w.ops.confirmation.lock().unwrap() = None;
    let env = FakeEnv::new(&w);
    env.say("buildings_build", vec![build_answer(false, "", 0, false), build_answer(true, "S1", 1, true), build_answer(false, "", 0, false), build_answer(true, "S2", 2, false)]);
    env.say("buildings_cai_rows", vec![Ok("{}".into())]);
    let buildings = Buildings { state: &w.state, env: &env };
    let mods = vec![a_mod("a.pack", 1.0, 1.0)];
    let full_builds = || env.calls_of("buildings_build").iter().filter(|build| build.get("cacheOnly").is_none()).count();
    buildings.cai_rows(mods.clone(), "c", None).await;
    assert_eq!(full_builds(), 1);
    let before = w.ops.order().len();
    buildings.cai_rows(mods.clone(), "c", None).await;
    assert_eq!(w.ops.order().len(), before, "a reuse does no cache or index work");
    *w.ops.confirmation.lock().unwrap() = Some(5);
    let request = w.state.capture_index_request().unwrap();
    assert!(w.state.resolve_index(&w.ops_shared(), &request, true).await.confirmation.is_some());
    buildings.cai_rows(mods.clone(), "c", None).await;
    assert_eq!(full_builds(), 2, "rebuilt once");
    buildings.cai_rows(mods, "c", None).await;
    assert_eq!(full_builds(), 2);
}

#[tokio::test]
async fn only_warhammer_3_has_buildings_and_ancillaries() {
    let w = world("bld-game");
    let env = FakeEnv::new(&w);
    set_game(&w.state, "wh2", &w.data(), &["db.pack"], Some("en"), false);
    assert_eq!(parse(&Buildings { state: &w.state, env: &env }.cai_rows(vec![], "c", None).await)["error"], "Buildings are available only for Warhammer 3");
    assert_eq!(parse(&Ancillaries { state: &w.state, env: &env }.detail(vec![], "k", None).await)["error"], "Ancillaries are available only for Warhammer 3");
    set_game(&w.state, "wh3", "", &["db.pack"], Some("en"), false);
    assert_eq!(parse(&Buildings { state: &w.state, env: &env }.cai_rows(vec![], "c", None).await)["error"], "Warhammer 3 data folder is not configured");
    assert!(env.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_ancillaries_catalog_text_has_the_same_three_fields_for_the_ancillaries_tables() {
    let w = world("anc-catalog");
    let env = FakeEnv::new(&w);
    env.say("ancillaries_build", vec![build_answer(true, "ASIG", 3, false)]);
    env.say("ancillaries_catalog", vec![Ok(r#"{"items":[]}"#.into())]);
    env.say("table_schemas", vec![Ok(r#"{"schemas":{"ancillaries_tables":{"version":0}}}"#.into())]);
    let anc = Ancillaries { state: &w.state, env: &env };
    let text = anc.catalog(vec![a_mod("a.pack", 1.0, 5.0)], None).await;
    let db_pack = serde_json::to_string(&crate::app::folders::node_join(&[&w.data(), "db.pack"])).unwrap();
    // The backend picks the version; the app layer asks for the Ancillaries tables only.
    assert_eq!(text, format!(r#"{{"success":true,"catalog":{{"dbPackPath":{db_pack},"tableSchemas":{{"ancillaries_tables":{{"version":0}}}},"moddersPrefix":"","items":[]}}}}"#));
    assert_eq!(env.calls_of("ancillaries_catalog"), vec![json!({ "signature": "ASIG", "iconGeneration": 3 })]);
}

#[tokio::test]
async fn pending_rows_keep_the_order_of_the_json_they_are_read_from_up_to_the_backend_call() {
    let w = world("pending-order");
    let env = FakeEnv::new(&w);
    env.say("buildings_build", vec![build_answer(true, "SIG", 1, false)]);
    env.say("buildings_region_view", vec![Ok(r#"{"view":{}}"#.into())]);
    env.say("ancillaries_build", vec![build_answer(true, "ASIG", 1, false)]);
    env.say("ancillaries_detail", vec![Ok(r#"{"detail":null}"#.into())]);
    // Neither the tables nor the values are sorted, so an object that sorted its keys on the way would show. The text is read
    // directly here: a real invoke body goes through `serde_json::Value` first and arrives sorted.
    let text = r#"{"building_levels_tables":[{"id":"a","values":{"zz":"1","aa":"2"}}],"__loc__":[{"id":"b","values":{"key":""}}]}"#;
    let renderer = format!(r#"{{"mods":[],"query":{{}},"key":"k","pendingRows":{text}}}"#);
    let region: AppBuildingsRegionArgs = serde_json::from_str(&renderer).unwrap();
    let detail: AppAncillariesDetailArgs = serde_json::from_str(&renderer).unwrap();
    let mods = vec![a_mod("a.pack", 1.0, 5.0)];
    Buildings { state: &w.state, env: &env }.region_view(mods.clone(), region.query, region.pending_rows).await;
    Ancillaries { state: &w.state, env: &env }.detail(mods, "k", detail.pending_rows).await;
    let pending = env.pending.lock().unwrap().clone();
    assert_eq!(pending, [("buildings_region_view".to_owned(), text.to_owned()), ("ancillaries_detail".to_owned(), text.to_owned())]);
}

#[tokio::test]
async fn an_invalid_region_query_is_refused_with_the_message_of_the_command_arguments() {
    let w = world("bld-bad-query");
    let env = FakeEnv::new(&w);
    env.say("buildings_build", vec![build_answer(true, "SIG", 1, false)]);
    let query = json!({ "campaign": "c", "mode": "nope", "region": 1 });
    let text = Buildings { state: &w.state, env: &env }.region_view(vec![a_mod("a.pack", 1.0, 5.0)], query.clone(), None).await;
    let whole = json!({ "iconGeneration": 1, "query": query, "signature": "SIG" }).to_string();
    let expected = serde_json::from_str::<BuildingsRegionViewArgs>(&whole).unwrap_err().to_string();
    assert_eq!(parse(&text), json!({ "success": false, "error": expected }));
    assert!(env.calls_of("buildings_region_view").is_empty());
}

#[tokio::test]
async fn the_map_resolves_the_index_once_under_its_own_capture_when_the_model_is_on_disk() {
    let w = world("map-index");
    let env = FakeEnv::new(&w);
    env.say("buildings_build", vec![build_answer(true, "FROM-DISK", 1, false)]);
    env.say("esf_map", vec![Ok(r#"{"payloadJson":"{}"}"#.into())]);
    let (state, dir) = (w.state.clone(), w.dir.clone());
    let switched = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = switched.clone();
    w.ops.on(move |_| {
        if !flag.swap(true, std::sync::atomic::Ordering::SeqCst) {
            set_game(&state, "rome2", &dir.join("other-data").to_string_lossy(), &["other.pack", "local_fr.pack"], Some("fr"), true);
        }
    });
    let buildings = Buildings { state: &w.state, env: &env };
    assert_eq!(buildings.esf_map(vec![a_mod("original.pack", 1.0, 1.0)], Some("test_campaign".into())).await, r#"{"success":true,"map":{}}"#);
    // The quick build asks no index; the map's own resolve is the only one, made for the captured request.
    assert_eq!(w.ops.order().iter().filter(|op| op.as_str() == "index").count(), 1, "{:?}", w.ops.order());
    let builds = env.calls_of("buildings_build");
    assert_eq!(builds.len(), 1);
    assert_eq!((builds[0]["game"].clone(), builds[0]["language"].clone(), builds[0]["cacheOnly"].clone(), builds[0]["vanillaPackIndex"].clone()), (json!("wh3"), json!("en"), json!(true), Value::Null));
    assert_eq!(builds[0]["mods"], json!([{ "path": "original.pack", "loadOrder": 1.0, "lastChangedLocal": 1.0 }]));
    let call = &env.calls_of("esf_map")[0];
    assert_eq!(call["build"]["game"], "wh3");
    assert_eq!(call["build"]["dataFolder"], w.data());
    assert_eq!(call["build"]["vanillaPackIndex"]["identity"]["game"], "wh3");
    assert_eq!(call["build"]["campaign"], "test_campaign");
    let all = serde_json::to_string(call).unwrap();
    assert!(!all.contains("other-data") && !all.contains("\"fr\""), "game B leaked into the map: {all}");
}

#[tokio::test]
async fn an_unknown_ancillary_has_no_detail_field_and_a_known_one_keeps_the_row_issues() {
    let w = world("anc-unknown");
    let env = FakeEnv::new(&w);
    env.say("ancillaries_build", vec![build_answer(true, "A", 1, false)]);
    let anc = Ancillaries { state: &w.state, env: &env };
    let mods = vec![a_mod("a.pack", 1.0, 5.0)];
    env.say("ancillaries_detail", vec![Ok(r#"{"detail":null}"#.into())]);
    assert_eq!(anc.detail(mods.clone(), "none", None).await, r#"{"success":true}"#);
    env.say("ancillaries_detail", vec![Ok(r#"{"detail":null,"rowIssues":[]}"#.into())]);
    assert_eq!(anc.detail(mods.clone(), "none", None).await, r#"{"success":true,"rowIssues":[]}"#);
    env.say("ancillaries_detail", vec![Ok(r#"{"detail":{"effects":[]},"rowIssues":[]}"#.into())]);
    assert_eq!(anc.detail(mods, "k", None).await, r#"{"success":true,"detail":{"effects":[]},"rowIssues":[]}"#);
}

#[tokio::test]
async fn the_catalog_schemas_and_db_pack_path_come_from_the_capture_of_the_same_call() {
    let w = world("bld-catalog-capture");
    let env = FakeEnv::new(&w);
    w.state.txn(|tx| tx.set("moddersPrefix", "mp_".into()));
    env.say("buildings_build", vec![build_answer(true, "SIG", 1, false)]);
    env.say("buildings_catalog", vec![Ok(r#"{"x":1}"#.into())]);
    env.say("table_schemas", vec![Ok(r#"{"schemas":{}}"#.into())]);
    // The app switches games while the model is being looked up, after the capture was taken.
    let (state, dir) = (w.state.clone(), w.dir.clone());
    w.ops.on(move |_| set_game(&state, "rome2", &dir.join("other-data").to_string_lossy(), &["other.pack"], Some("fr"), true));
    let text = Buildings { state: &w.state, env: &env }.catalog(vec![a_mod("a.pack", 1.0, 5.0)], None).await;
    let db_pack = serde_json::to_string(&crate::app::folders::node_join(&[&w.data(), "db.pack"])).unwrap();
    assert!(text.starts_with(&format!(r#"{{"success":true,"catalog":{{"dbPackPath":{db_pack},"tableSchemas":{{}},"moddersPrefix":"mp_""#)), "{text}");
    let call = &env.calls_of("table_schemas")[0];
    assert!(!serde_json::to_string(call).unwrap().contains("other-data"), "{call}");
    assert_eq!(call["game"], "wh3");
    assert_eq!(call["tables"].as_array().unwrap().len(), super::tables::BUILDINGS_TABLES.len());
}
