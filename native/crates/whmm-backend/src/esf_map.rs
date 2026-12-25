//! The campaign map's data load on Rust (S3e part 1): `esf_map_build` = `loadEsfMapData` (startpos and map asset
//! selection, the map payload, the background images) and `esf_map_slot_templates` = `loadStartposRegionSlotTemplates`.
//! The builders live in `whmm-features` (`esf_map::*`); this module maps the arguments, opens the WVPI and keeps the
//! CPU work on the rayon pool. `esf_map` (S3e part 2) is the app's command: the selection is planned on every call
//! (cheap), the undecorated payload and its images are cached by the plan's inputs (memory, then disk), and the
//! decoration over the buildings model runs per call. `esf_map_build` is the raw load without cache or decoration.
#[cfg(any(test, feature = "test-harness"))]
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use whmm_core::pack::PackGame;
use whmm_features::buildings::view::IconUrls;
use whmm_features::esf_map::cache::{
    cache_key, cleanup_images, read_entry, store_image, touch_images, write_entry, MapEntry,
};
#[cfg(any(test, feature = "test-harness"))]
use whmm_features::esf_map::data::base64;
use whmm_features::esf_map::decorate::{decorate_payload, DecorInput};
use whmm_features::esf_map::loader::{build_planned_esf_map, plan_esf_map, LoadArgs, MapPng, DEFAULT_ESF_CAMPAIGN};
#[cfg(any(test, feature = "test-harness"))]
use whmm_features::esf_map::loader::{load_esf_map_data, load_startpos_region_slot_templates, SlotArgs, SlotSource};
use whmm_features::skills::JsObject;

use crate::buildings::{base_data, model_for};

use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::vanilla_pack_cache::{resolve_index, VanillaPackIndexArg};

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EsfMapModArg {
    pub path: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EsfMapBuildArgs {
    /// Game id; only `wh3` has a campaign map.
    pub game: String,
    /// The game's `data` folder (the loose vanilla startpos files are in `campaigns` under it).
    pub data_folder: String,
    /// Every vanilla pack path in load order (scanned when there is no pack index).
    #[serde(default)]
    pub vanilla_pack_paths: Vec<String>,
    /// The English localisation pack paths (`getVanillaLocalisationPackPaths(.., true)`): the text layer of the map.
    #[serde(default)]
    pub english_localization_pack_paths: Vec<String>,
    /// The vanilla pack index (`WVPI`): null when none can exist; unconfirmed (no path, or a file that does not hold
    /// the identity) scans the vanilla packs like a missing index.
    pub vanilla_pack_index: Option<VanillaPackIndexArg>,
    /// Enabled mods in `sortByNameAndLoadOrder` order (the last one wins).
    pub mods: Vec<EsfMapModArg>,
    /// The requested campaign key; `wh3_main_combi` when absent.
    #[serde(default)]
    #[specta(optional)]
    pub campaign: Option<String>,
}

#[cfg(any(test, feature = "test-harness"))]
/// A PNG the map shows.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EsfMapPngImage {
    pub width: u32,
    pub height: u32,
    pub png_base64: String,
}

#[cfg(any(test, feature = "test-harness"))]
/// A file the answer depended on.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EsfMapInputFile {
    pub path: String,
    /// `startpos` (a loose vanilla startpos), `mod` (a pack holding a startpos or a map asset, in load order) or
    /// `vanilla` (a vanilla pack a chosen file was read from).
    pub kind: String,
    #[serde(default)]
    #[specta(optional)]
    pub size: Option<f64>,
    #[serde(default)]
    #[specta(optional)]
    pub mtime_ms: Option<f64>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EsfMapTiming {
    pub phase: String,
    pub ms: f64,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EsfMapBuildResult {
    /// What `JSON.stringify(await loadEsfMapData(..))` gives with both images `null`: the payload before the handler's
    /// decoration (settlement types, climates, provinces, factions are the loader's empty values).
    pub payload_json: String,
    /// The campaign the map is of (the startpos's own spelling).
    pub campaign_key: String,
    /// The background layer, scaled to the map grid; `null` in the payload JSON.
    #[serde(default)]
    #[specta(optional)]
    pub background_image: Option<EsfMapPngImage>,
    /// The text layer at its own resolution; `null` in the payload JSON.
    #[serde(default)]
    #[specta(optional)]
    pub background_text_image: Option<EsfMapPngImage>,
    /// The files the answer depends on, for the caller's cache key.
    pub inputs: Vec<EsfMapInputFile>,
    pub timings: Vec<EsfMapTiming>,
}

#[cfg(any(test, feature = "test-harness"))]
fn png_image(png: Option<MapPng>) -> Option<EsfMapPngImage> {
    png.map(|p| EsfMapPngImage { width: p.width as u32, height: p.height as u32, png_base64: base64(&p.png) })
}

fn game_of(id: &str) -> Result<PackGame, CommandError> {
    PackGame::from_id(id).ok_or_else(|| CommandError::invalid_args(format!("Unknown game {id}")))
}

#[cfg(any(test, feature = "test-harness"))]
/// Builds the map payload and images (the TypeScript `loadEsfMapData`). Errors carry the TypeScript messages.
#[specta::specta]
pub async fn esf_map_build(ctx: CommandContext, args: EsfMapBuildArgs) -> Result<EsfMapBuildResult, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_heavy(move || {
            ctx.check_cancelled()?;
            let registry = &ctx.backend().shared.caches;
            let used = resolve_index(registry, args.vanilla_pack_index.as_ref());
            let index = used.index().cloned();
            let mods: Vec<String> = args.mods.iter().map(|m| m.path.clone()).collect();
            let campaign = args.campaign.clone().unwrap_or_else(|| DEFAULT_ESF_CAMPAIGN.to_string());
            let loaded = load_esf_map_data(&LoadArgs {
                game_id: &args.game,
                game,
                data_folder: &args.data_folder,
                vanilla_pack_paths: &args.vanilla_pack_paths,
                english_loc_pack_paths: &args.english_localization_pack_paths,
                index: index.as_deref(),
                mods: &mods,
                campaign: &campaign,
            })
            .map_err(CommandError::internal)?;
            ctx.check_cancelled()?;
            Ok(EsfMapBuildResult {
                payload_json: loaded.payload_json,
                campaign_key: loaded.campaign_key,
                background_image: png_image(loaded.background),
                background_text_image: png_image(loaded.background_text),
                inputs: loaded
                    .inputs
                    .into_iter()
                    .map(|i| EsfMapInputFile { path: i.path, kind: i.kind.to_string(), size: i.size.map(|s| s as f64), mtime_ms: i.mtime_ms })
                    .collect(),
                timings: loaded.timings_ms.into_iter().map(|(phase, ms)| EsfMapTiming { phase: phase.to_string(), ms }).collect(),
            })
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EsfMapSlotTemplatesArgs {
    pub game: String,
    pub data_folder: String,
    /// Enabled mods in `sortByNameAndLoadOrder` order.
    pub mods: Vec<EsfMapModArg>,
    /// The disk cache file; without it only the process memory caches.
    #[serde(default)]
    #[specta(optional)]
    pub cache_path: Option<String>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EsfMapSlotTemplatesResult {
    /// DB shaped rows (`campaign`, `region`, `slot_template`, `slot_type`): what `buildings_build` takes as
    /// `startposSlotTemplateRows`.
    pub rows: Vec<BTreeMap<String, String>>,
    /// The cache key (the effective startpos files).
    pub signature: String,
    /// `memory`, `disk`, `built` or `none`.
    pub source: String,
}

#[cfg(any(test, feature = "test-harness"))]
/// `loadStartposRegionSlotTemplates`: the Buildings startpos rows, keyed on the effective startpos files.
#[specta::specta]
pub async fn esf_map_slot_templates(ctx: CommandContext, args: EsfMapSlotTemplatesArgs) -> Result<EsfMapSlotTemplatesResult, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_heavy(move || {
            ctx.check_cancelled()?;
            let mods: Vec<String> = args.mods.iter().map(|m| m.path.clone()).collect();
            let loaded = load_startpos_region_slot_templates(&SlotArgs {
                game_id: &args.game,
                game,
                data_folder: &args.data_folder,
                mods: &mods,
                cache_path: args.cache_path.as_deref(),
            });
            Ok(EsfMapSlotTemplatesResult {
                rows: loaded.rows.iter().map(|r| r.to_db_row()).collect(),
                signature: loaded.signature,
                source: match loaded.source {
                    SlotSource::Memory => "memory",
                    SlotSource::Disk => "disk",
                    SlotSource::Built => "built",
                    SlotSource::None => "none",
                }
                .to_string(),
            })
        })
        .await?
}

// ---------------------------------------------------------------------------------------------------------------
// esf_map

/// The cached undecorated map (one entry: the map of the last request).
#[derive(Default)]
pub(crate) struct EsfMapState {
    entry: Mutex<Option<Arc<MapEntry>>>,
    /// One load at a time: a second identical request waits and then hits the memory entry.
    build: Mutex<()>,
}

impl EsfMapState {
    /// Drops the cached map.
    pub(crate) fn clear(&self) {
        *self.entry.lock().expect("map entry") = None;
    }
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EsfMapDiplomacyIcon {
    pub key: String,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EsfMapArgs {
    /// The load, as for `esf_map_build`.
    pub build: EsfMapBuildArgs,
    /// The Buildings model the decoration reads (`buildings_build`).
    pub buildings_signature: String,
    /// The icon asset generation the flag URLs carry.
    pub icon_generation: u32,
    /// `diplomacyIconUrls` in the order given (main builds them from the Buildings handle).
    pub diplomacy_icon_urls: Vec<EsfMapDiplomacyIcon>,
    pub app_version: String,
    /// The disk cache file of the undecorated payload.
    pub cache_path: String,
    /// The folder of the content-addressed image files (`<sha256>.png`) the `whmm://map-cache/` protocol serves.
    pub image_dir: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EsfMapResult {
    /// The map payload as the renderer takes it (`JSON.stringify` of `EsfMapPayload`): decorated, with the images as
    /// `whmm://map-cache/` URLs and `diplomacyIconUrls` last.
    pub payload_json: String,
    /// `memory`, `disk` or `built`.
    pub source: String,
    pub timings: Vec<EsfMapTiming>,
}

fn load_args<'a>(args: &'a EsfMapBuildArgs, game: PackGame, mods: &'a [String], campaign: &'a str, index: Option<&'a whmm_core::vanilla_pack_index::VanillaPackIndex>) -> LoadArgs<'a> {
    LoadArgs {
        game_id: &args.game,
        game,
        data_folder: &args.data_folder,
        vanilla_pack_paths: &args.vanilla_pack_paths,
        english_loc_pack_paths: &args.english_localization_pack_paths,
        index,
        mods,
        campaign,
    }
}

/// The index is resolved ONCE per call: the plan reads it, the build after it uses the same `IndexUse`, and the key's
/// `wvpi` part is the stamp taken before that index was opened (null when none was used), so a file replaced after the
/// open can never give this plan's result the new file's stamp.
fn plan_and_key(
    registry: &crate::vanilla_cache::CacheRegistry,
    build: &EsfMapBuildArgs,
    game: PackGame,
    mods: &[String],
    campaign: &str,
    app_version: &str,
) -> Result<(crate::vanilla_pack_cache::IndexUse, whmm_features::esf_map::loader::MapPlan, String, f64), CommandError> {
    let used = resolve_index(registry, build.vanilla_pack_index.as_ref());
    // The "plan" timing starts after the index is open, as before.
    let started = Instant::now();
    let plan = {
        let load = load_args(build, game, mods, campaign, used.index().map(|index| index.as_ref()));
        plan_esf_map(&load).map_err(CommandError::internal)?
    };
    let key = cache_key(&build.game, &build.data_folder, used.stamp_text(), app_version, &plan);
    Ok((used, plan, key, ms(started)))
}

fn images_of(entry: &MapEntry) -> Vec<&whmm_features::esf_map::decorate::ImageRef> {
    entry.background.iter().chain(entry.background_text.iter()).collect()
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

/// The map payload for the enabled mods, decorated with the Buildings model's data (factions with flag URLs, climates,
/// provinces, settlement types). Errors carry the TypeScript messages; `BUILDINGS_MODEL_MISSING` / `_STALE` when the
/// Buildings model is not the one asked for.
#[specta::specta]
pub async fn esf_map(ctx: CommandContext, args: EsfMapArgs) -> Result<EsfMapResult, CommandError> {
    let game = game_of(&args.build.game)?;
    let model = model_for(&ctx, &args.buildings_signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_heavy(move || {
            ctx.check_cancelled()?;
            let mut timings: Vec<EsfMapTiming> = Vec::new();
            let registry = &ctx.backend().shared.caches;
            let mods: Vec<String> = args.build.mods.iter().map(|m| m.path.clone()).collect();
            let campaign = args.build.campaign.clone().unwrap_or_else(|| DEFAULT_ESF_CAMPAIGN.to_string());

            let (used, plan, key, plan_ms) = plan_and_key(registry, &args.build, game, &mods, &campaign, &args.app_version)?;
            let index = used.index().cloned();
            let load = load_args(&args.build, game, &mods, &campaign, index.as_deref());
            timings.push(EsfMapTiming { phase: "plan".to_string(), ms: plan_ms });
            ctx.check_cancelled()?;

            let state = &ctx.backend().shared.esf_map;
            let _one_at_a_time = state.build.lock().expect("map lock");
            let image_dir = Path::new(&args.image_dir);
            let started = Instant::now();
            let mut source = "memory";
            let mut entry: Option<Arc<MapEntry>> = state.entry.lock().expect("map entry").clone().filter(|e| e.key == key);
            if let Some(found) = &entry {
                // the image files are the protocol's: a missing one makes the entry unusable
                if !touch_images(image_dir, &images_of(found)) {
                    entry = None;
                }
            }
            if entry.is_none() {
                source = "disk";
                entry = read_entry(&args.cache_path, &key).filter(|e| touch_images(image_dir, &images_of(e))).map(Arc::new);
            }
            let entry = match entry {
                Some(entry) => entry,
                None => {
                    source = "built";
                    let loaded = build_planned_esf_map(&load, plan).map_err(CommandError::internal)?;
                    ctx.check_cancelled()?;
                    let store = |png: &Option<MapPng>| -> Result<_, CommandError> {
                        png.as_ref().map(|p| store_image(image_dir, p)).transpose().map_err(CommandError::internal)
                    };
                    let (background, background_text) = (store(&loaded.background)?, store(&loaded.background_text)?);
                    let input = DecorInput::parse(&loaded.payload_json).map_err(CommandError::internal)?;
                    let entry = MapEntry { key, payload_json: loaded.payload_json, input, background, background_text };
                    write_entry(&args.cache_path, &entry);
                    let keep = images_of(&entry).iter().map(|i| i.hash.clone()).collect();
                    cleanup_images(image_dir, &keep, std::time::SystemTime::now());
                    Arc::new(entry)
                }
            };
            *state.entry.lock().expect("map entry") = Some(entry.clone());
            timings.push(EsfMapTiming { phase: source.to_string(), ms: ms(started) });
            ctx.check_cancelled()?;

            let started = Instant::now();
            let data = base_data(&model)?;
            let icons = IconUrls { loaded: &model.loaded, generation: args.icon_generation };
            let diplomacy = serde_json::to_string(&JsObject(args.diplomacy_icon_urls.iter().map(|i| (i.key.clone(), i.url.clone())).collect()))
                .map_err(|e| CommandError::internal(e.to_string()))?;
            let payload_json = decorate_payload(&entry.payload_json, &entry.input, data, &icons, entry.background.as_ref(), entry.background_text.as_ref(), &diplomacy)
                .map_err(CommandError::internal)?;
            timings.push(EsfMapTiming { phase: "decorate".to_string(), ms: ms(started) });
            Ok(EsfMapResult { payload_json, source: source.to_string(), timings })
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![esf_map, esf_map_build, esf_map_slot_templates]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Backend, NullSink};
    use serde_json::{json, Value};
    use whmm_features::esf_map::test_world::*;

    fn backend() -> Backend {
        Backend::new("1.0.0", Arc::new(NullSink))
    }

    async fn call(b: &Backend, name: &str, args: Value) -> Result<Value, CommandError> {
        b.call(name, &args.to_string(), None).await.map(|s| serde_json::from_str(&s).unwrap())
    }

    const REGIONS: [Region<'static>; 2] = [
        Region { index: 1, key: "wh3_main_combi_region_a", owner: "f_a", slots: &[("tmpl_main", "primary")], building: "b_main" },
        Region { index: 2, key: "wh3_main_combi_region_b", owner: "f_b", slots: &[("tmpl_b", "primary")], building: "b_b" },
    ];

    fn world(tag: &str) -> World {
        let w = World::new(tag);
        w.write("data/campaigns/wh3_main_combi/startpos.esf", &startpos("wh3_main_combi", "wh3_main_combi", &REGIONS));
        w.write(
            "data/data_maps.pack",
            &pack(&[
                ("campaign_maps\\wh3_main_combi\\map_data.esf", map_data_region_areas("wh3_main_combi_region_a", "wh3_main_combi_region_b")),
                ("campaign_maps\\wh3_main_combi\\wh3_main_combi_map.dds", dds(0xf800)),
            ]),
        );
        w
    }

    fn build_args(w: &World, mods: &[String]) -> Value {
        json!({
            "game": "wh3",
            "dataFolder": w.data,
            "vanillaPackPaths": [w.path("data/data_maps.pack")],
            "englishLocalizationPackPaths": [],
            "mods": mods.iter().map(|m| json!({"path": m, "loadOrder": 3})).collect::<Vec<_>>(),
        })
    }

    #[tokio::test]
    async fn build_answers_the_payload_images_inputs_and_timings() {
        let w = world("be-build");
        let b = backend();
        let answer = call(&b, "esf_map_build", build_args(&w, &[])).await.unwrap();
        let payload: Value = serde_json::from_str(answer["payloadJson"].as_str().unwrap()).unwrap();
        assert_eq!(payload["campaignKey"], "wh3_main_combi");
        assert_eq!(answer["campaignKey"], "wh3_main_combi");
        assert_eq!(payload["backgroundImage"], Value::Null, "the images travel beside the payload");
        assert_eq!(payload["regionCount"], 2);
        assert_eq!(answer["backgroundImage"]["width"], 4);
        assert_eq!(answer["backgroundImage"]["height"], 2);
        let png = answer["backgroundImage"]["pngBase64"].as_str().unwrap();
        assert!(png.starts_with("iVBORw0KGgo"), "a PNG signature in base64");
        assert!(answer.get("backgroundTextImage").is_none() || answer["backgroundTextImage"].is_null());
        let kinds: Vec<&str> = answer["inputs"].as_array().unwrap().iter().map(|i| i["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["startpos", "vanilla"]);
        assert!(answer["inputs"][0]["size"].as_f64().unwrap() > 0.0);
        let phases: Vec<&str> = answer["timings"].as_array().unwrap().iter().map(|t| t["phase"].as_str().unwrap()).collect();
        assert!(phases.contains(&"mapData") && phases.contains(&"candidates"));
        // the campaign argument
        let mut args = build_args(&w, &[]);
        args["campaign"] = json!("wh3_main_nope");
        assert_eq!(call(&b, "esf_map_build", args).await.unwrap()["campaignKey"], "wh3_main_combi");
    }

    #[tokio::test]
    async fn build_errors_carry_the_typescript_messages() {
        let w = world("be-errors");
        let b = backend();
        let mut args = build_args(&w, &[]);
        args["game"] = json!("wh2");
        let err = call(&b, "esf_map_build", args).await.unwrap_err();
        assert_eq!((err.code.as_str(), err.message.as_str()), ("INTERNAL", "The campaign map is available only for Warhammer 3."));
        let mut args = build_args(&w, &[]);
        args["game"] = json!("nope");
        assert_eq!(call(&b, "esf_map_build", args).await.unwrap_err().code, "INVALID_ARGS");
        let mut args = build_args(&w, &[]);
        args["dataFolder"] = json!("");
        assert_eq!(call(&b, "esf_map_build", args).await.unwrap_err().message, "The Warhammer 3 data folder is not configured.");
        let empty = World::new("be-empty");
        let err = call(&b, "esf_map_build", build_args(&empty, &[])).await.unwrap_err();
        assert_eq!(err.message, "No campaign startpos.esf was found in the enabled mods or Warhammer 3's data/campaigns folders.");
    }

    #[tokio::test]
    async fn slot_templates_command_caches_by_the_effective_startpos_files() {
        let w = world("be-slots");
        let b = backend();
        let cache = w.path("cache/slots.bin");
        let ask = |mods: &[String]| json!({"game": "wh3", "dataFolder": w.data, "mods": mods.iter().map(|m| json!({"path": m})).collect::<Vec<_>>(), "cachePath": cache});
        let first = call(&b, "esf_map_slot_templates", ask(&[])).await.unwrap();
        assert_eq!(first["source"], "built");
        assert_eq!(first["rows"].as_array().unwrap().len(), 2);
        assert_eq!(first["rows"][0], json!({"campaign": "wh3_main_combi", "region": "wh3_main_combi_region_a", "slot_template": "tmpl_main", "slot_type": "primary"}));
        let idle = w.write("mods/idle.pack", &pack(&[("db\\x\\y", vec![1])]));
        let second = call(&b, "esf_map_slot_templates", ask(&[idle])).await.unwrap();
        assert_eq!(second["source"], "memory");
        assert_eq!(second["signature"], first["signature"], "a mod without a startpos keeps the key");
        let with = w.write(
            "mods/with.pack",
            &pack(&[("campaigns\\wh3_main_combi\\startpos.esf", startpos("wh3_main_combi", "wh3_main_combi", &[Region { index: 1, key: "wh3_main_combi_region_a", owner: "f", slots: &[("tmpl_mod", "primary")], building: "" }]))]),
        );
        let third = call(&b, "esf_map_slot_templates", ask(&[with])).await.unwrap();
        assert_eq!(third["source"], "built");
        assert_ne!(third["signature"], first["signature"]);
        assert_eq!(third["rows"].as_array().unwrap().len(), 1);
    }

    /// The campaign map's cache key, as `esf_map` takes it: the index is resolved once and the key's `wvpi` is the
    /// stamp taken before that index was opened, in the text `identity_text` gives for the file.
    fn key_of(b: &Backend, w: &World, arg: Value) -> Value {
        let mut args = build_args(w, &[]);
        args["vanillaPackIndex"] = arg;
        let build: EsfMapBuildArgs = serde_json::from_value(args).unwrap();
        let (_, _, key, _) = plan_and_key(&b.shared.caches, &build, PackGame::from_id("wh3").unwrap(), &[], "wh3_main_combi", "1.0.0").unwrap();
        serde_json::from_str(&key).unwrap()
    }

    fn map_index(w: &World) -> String {
        crate::index_test_support::write_index(
            &w.dir,
            "wvpi.bin",
            &[("campaign_maps\\wh3_main_combi\\map_data.esf", 0), ("campaign_maps\\wh3_main_combi\\wh3_main_combi_map.dds", 0)],
            &["data_maps.pack"],
            1,
        )
    }

    #[test]
    fn the_key_has_the_stamp_of_the_index_that_was_used() {
        use crate::index_test_support::index_arg;
        let (w, b) = (world("be-key"), backend());
        let index = map_index(&w);
        let stamp = whmm_features::esf_map::cache::identity_text(&index);
        assert_eq!(key_of(&b, &w, index_arg(Some(&index), 1))["wvpi"], json!(stamp));
        // no index used: null (unconfirmed by identity, without a path, or none possible)
        for arg in [index_arg(Some(&index), 2), index_arg(None, 1), Value::Null] {
            assert_eq!(key_of(&b, &w, arg.clone())["wvpi"], Value::Null, "{arg}");
        }
    }

    /// The file is replaced after the index was opened and before the key is made: the result stays under the stamp of
    /// the file it was read from, so the new file's key can never find it.
    #[test]
    fn a_file_replaced_after_the_open_does_not_give_the_result_the_new_stamp() {
        use crate::index_test_support::{bump_mtime, index_arg};
        let (w, b) = (world("be-race"), backend());
        let index = map_index(&w);
        let before = whmm_features::esf_map::cache::identity_text(&index);
        let hooked = index.clone();
        crate::vanilla_pack_cache::AFTER_RESOLVE.lock().unwrap().push((index.clone(), Box::new(move || bump_mtime(std::path::Path::new(&hooked)))));
        let raced = key_of(&b, &w, index_arg(Some(&index), 1));
        crate::vanilla_pack_cache::AFTER_RESOLVE.lock().unwrap().retain(|(path, _)| *path != index);
        let after = whmm_features::esf_map::cache::identity_text(&index);
        assert_ne!(before, after);
        assert_eq!(raced["wvpi"], json!(before), "the stamp from before the open");
        assert_eq!(key_of(&b, &w, index_arg(Some(&index), 1))["wvpi"], json!(after), "the next call sees the new file");
    }
}
