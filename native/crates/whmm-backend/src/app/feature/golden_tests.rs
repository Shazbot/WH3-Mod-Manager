// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! The feature answers on the synthetic worlds against the committed goldens (`test/fixtures/*SyntheticGolden.json`,
//! `*SavesGolden.json`), through the app's commands: what the `test/*/…Synthetic.node.test.ts` files and
//! `unitViewerAssetsTsGolden.node.test.ts` check. Worlds and requests are the frozen `test/fixtures/goldenInputs`.
use std::sync::Arc;

use serde_json::Value;
use whmm_core::json::{Json, JsonObject};
use whmm_core::sha256::sha256_hex;

use super::args::*;
use super::test_args::*;
use crate::app::generated_tables::SaveKind;
use crate::app::state::test_support::Recorder;
use crate::app::state::PlatformFacts;
use crate::golden_support::*;
use crate::Backend;

/// A backend over `userData` `<world>/<user>` with the game set up as the Vitest harnesses set `appData`.
struct App {
    backend: Backend,
}

impl App {
    fn new(world: &World, user: &str, vanilla_packs: &[&str], language: &str, english: bool) -> App {
        let user_data = world.path(user);
        std::fs::create_dir_all(&user_data).unwrap();
        let backend = Backend::new("golden", Arc::new(Recorder::default()));
        let facts = PlatformFacts {
            is_dev: false,
            app_version: "0.0.0-test".into(),
            user_data_dir: user_data,
            exe_dir: String::new(),
            start_args: Vec::new(),
            os_locale: Some("en-US".into()),
            schema_dir: schema_dir().to_string_lossy().into_owned(),
            asset_url_base: String::new(),
            resources_dir: String::new(),
            is_packaged: false,
        };
        backend.app().state().init_with(facts, true, true).unwrap();
        let app = App { backend };
        app.set("currentGame", Json::Str("wh3".into()));
        app.set("currentLanguage", Json::Str(language.into()));
        app.set("isUsingEnglishLocalizations", Json::Bool(english));
        app.set("skillTreesDisplayMode", Json::Str("tab".into()));
        app.data_folder(world, &world.path("game/data"));
        app.set("allVanillaPackNames", Json::Arr(vanilla_packs.iter().map(|name| Json::Str((*name).into())).collect()));
        app
    }

    fn set(&self, field: &str, value: Json) {
        let mut fields = JsonObject::new();
        fields.insert(field, value);
        self.backend.app().test_boot("", &fields).unwrap();
    }

    fn data_folder(&self, world: &World, data: &str) {
        let paths = object([
            ("gamePath", Json::Str(world.path("game"))),
            ("dataFolder", Json::Str(data.into())),
            ("customModFolders", Json::Arr(Vec::new())),
            ("modSourceOrder", Json::Arr(vec![Json::Str("data".into()), Json::Str("workshop".into())])),
        ]);
        self.set("gamesToGameFolderPaths", object([("wh3", paths)]));
    }

    /// Calls the typed method `command` stands for with `args`, and answers the JSON text of its result.
    async fn call_text(&self, command: &str, args: &str) -> String {
        fn read<A: serde::de::DeserializeOwned>(command: &str, args: &str) -> A {
            serde_json::from_str(args).unwrap_or_else(|error| panic!("{command}: {error}"))
        }
        fn saved(result: impl serde::Serialize) -> String {
            serde_json::to_string(&result).unwrap()
        }
        fn ok<T>(command: &str, result: Result<T, crate::CommandError>) -> T {
            result.unwrap_or_else(|error| panic!("{command}: {}", error.message))
        }
        let null = || "null".to_owned();
        let app = self.backend.app();
        let c = command;
        match command {
            "ancillaries_catalog" => {
                let a: AppAncillariesCatalogArgs = read(c, args);
                app.ancillaries_catalog_text(a.mods, a.pending_rows).await
            }
            "ancillaries_detail" => {
                let a: AppAncillariesDetailArgs = read(c, args);
                app.ancillaries_detail_text(a.mods, &a.key, a.pending_rows).await
            }
            "buildings_catalog" => {
                let a: AppBuildingsCatalogArgs = read(c, args);
                app.buildings_catalog_text(a.mods, a.pending_rows).await
            }
            "buildings_cai_rows" => {
                let a: AppBuildingsCaiArgs = read(c, args);
                app.buildings_cai_rows_text(a.mods, &a.chain_key, a.pending_rows).await
            }
            "buildings_region_view" => {
                let a: AppBuildingsRegionArgs = read(c, args);
                app.buildings_region_view_text(a.mods, a.query, a.pending_rows).await
            }
            "unit_viewer_details" => {
                let a: AppUnitViewerDetailsArgs = read(c, args);
                app.unit_viewer_details_text(&a.session_id, &a.unit_key).await
            }
            "unit_viewer_catalog" => app.unit_viewer_catalog_text(read::<AppModsArgs>(c, args).mods).await,
            "visuals_unit_parts" => app.unit_viewer_parts_text(read::<AppModsArgs>(c, args).mods).await,
            "visuals_units_data" => app.visuals_units_data_text(read::<AppModsArgs>(c, args).mods).await,
            "prewarm_unit_viewer_assets" => {
                let a: AppPrewarmArgs = read(c, args);
                app.unit_viewer_prewarm_text(&a.session_id, a.asset_paths).await
            }
            "skills_request_data" => {
                ok(c, app.skills_request_data(read::<AppModsArgs>(c, args).mods).await);
                null()
            }
            "skills_prefetch" => {
                let a: AppSubtypeArgs = read(c, args);
                app.skills_prefetch(&a.subtype, a.subtype_index).await.unwrap_or_else(null)
            }
            "skills_create_tree" => {
                let a: AppSkillsCreateTreeArgs = read(c, args);
                ok(c, app.skills_create_tree(&a.subtype, a.enabled_mods).await);
                null()
            }
            "skills_editor_data" => ok(c, app.skills_editor_data_text().await).unwrap_or_else(null),
            "save_skills_pack" | "save_skills_changes" => {
                let a: AppSaveSkillsArgs = read(c, args);
                let kind = if command == "save_skills_pack" { SaveKind::Pack } else { SaveKind::Changes };
                saved(app.save_skills(kind, a.data_json, a.now_ms).await)
            }
            "tech_node_sets" => ok(c, app.tech_node_sets_text(read::<AppTechArgs>(c, args).mods).await),
            "tech_tree" => {
                let a: AppTechTreeArgs = read(c, args);
                ok(c, app.tech_tree_text(&a.set_key, a.mods).await).unwrap_or_else(null)
            }
            "tech_model_key" => saved(ok(c, app.tech_model_key(read::<AppTechArgs>(c, args).mods).await)),
            "tech_catalog" => ok(c, app.tech_catalog_text(read::<AppTechArgs>(c, args).mods).await).unwrap_or_else(null),
            "save_technology_pack" | "save_technology_changes" => {
                let a: AppSaveTechnologyArgs = read(c, args);
                let kind = if command == "save_technology_pack" { SaveKind::Pack } else { SaveKind::Changes };
                saved(app.save_technology(kind, a.data_json, a.now_ms, a.mods).await)
            }
            other => panic!("no member {other}"),
        }
    }

    async fn call(&self, command: &str, args: &str) -> Json {
        let text = self.call_text(command, args).await;
        Json::parse(&text).unwrap_or_else(|error| panic!("{command}: {error}: {text}"))
    }
}

/// `{"mods":<mods>,<more>}`.
fn with_mods(mods: &str, more: &[(&str, &str)]) -> String {
    let more: String = more.iter().map(|(key, value)| format!(",\"{key}\":{value}")).collect();
    format!("{{\"mods\":{mods}{more}}}")
}

fn quoted(value: &str) -> String {
    Json::Str(value.into()).to_json_string()
}

fn normalised(world: &World, value: &Json) -> Json {
    map_strings(&world.portable(value, "ROOT"), &|text| without_icon_generation(text))
}

fn assert_scenarios(results: &[(String, Json)], golden_name: &str) {
    let expected = golden(golden_name);
    let mut names: Vec<String> = results.iter().map(|(name, _)| name.clone()).collect();
    let mut golden_names = keys(&expected);
    names.sort();
    golden_names.sort();
    assert_eq!(names, golden_names, "{golden_name}: cases");
    for (name, result) in results {
        assert_same(result, at(&expected, &[name]), &format!("{golden_name} {name}"));
    }
}

// ---- Ancillaries ------------------------------------------------------------------------------------------------------

async fn ancillaries_reads(app: &App, world: &World, mods: &str, with_pending: bool) -> Json {
    let catalog = app.call("ancillaries_catalog", &with_mods(mods, &[])).await;
    assert_eq!(at(&catalog, &["success"]), &Json::Bool(true), "{}", catalog.to_json_string());
    let catalog = at(&catalog, &["catalog"]).clone();
    let mut details = JsonObject::new();
    let mut entry_keys: Vec<String> = items(at(&catalog, &["ancillaries"])).iter().map(|entry| text(at(entry, &["key"])).to_string()).collect();
    entry_keys.push("no_such_ancillary".into());
    for key in &entry_keys {
        if !details.contains_key(key) {
            let response = app.call("ancillaries_detail", &with_mods(mods, &[("key", &quoted(key))])).await;
            details.insert(key.clone(), without(&response, "catalog"));
        }
    }
    let mut pending = JsonObject::new();
    if with_pending {
        for name in keys(at(&world.inputs, &["pending"])) {
            let rows = world.arg(&["pending", &name, "rows"]);
            let mut states = JsonObject::new();
            let mut pending_catalog = None;
            for key in items(at(&world.inputs, &["pending", &name, "keys"])) {
                let args = with_mods(mods, &[("key", &quoted(text(key))), ("pendingRows", &rows)]);
                let response = app.call("ancillaries_detail", &args).await;
                pending_catalog = pending_catalog.or_else(|| response.get("catalog").cloned());
                states.insert(text(key), without(&response, "catalog"));
            }
            let pending_catalog = match pending_catalog {
                Some(catalog) => catalog,
                None => at(&app.call("ancillaries_catalog", &with_mods(mods, &[("pendingRows", &rows)])).await, &["catalog"]).clone(),
            };
            pending.insert(name, object([("catalog", pending_catalog), ("details", Json::Obj(states))]));
        }
    }
    let answer = object([("catalog", catalog), ("details", Json::Obj(details)), ("pending", Json::Obj(pending))]);
    normalised(world, &answer)
}

const ANCILLARY_PACKS: [&str; 2] = ["db.pack", "local_en.pack"];

#[tokio::test]
async fn ancillaries_answers_are_the_golden_ones() {
    let world = World::load("ancillaries");
    let new = |user: &str| App::new(&world, user, &ANCILLARY_PACKS, "en", false);
    let mut results = Vec::new();
    for name in keys(at(&world.inputs, &["scenarios"])) {
        let mods = world.arg(&["scenarios", &name]);
        let app = new(&format!("userdata-{name}"));
        results.push((name.clone(), ancillaries_reads(&app, &world, &mods, name != "reversedInput").await));
    }
    assert_eq!(results.len(), 7);
    assert_scenarios(&results, "ancillariesSyntheticGolden.json");

    let of = |name: &str| results.iter().find(|(found, _)| found == name).unwrap().1.clone();
    let all = world.arg(&["scenarios", "all"]);
    // the finished model cache answers the same; without it the vanilla core cache is read
    assert_same(&ancillaries_reads(&new("userdata-all"), &world, &all, true).await, &of("all"), "model cache hit");
    std::fs::remove_file(world.path("userdata-all/ancillaries/model-cache-wh3.bin")).unwrap();
    assert_same(&ancillaries_reads(&new("userdata-all"), &world, &all, true).await, &of("all"), "core cache hit");
    // a mod toggle in one process answers like a fresh process
    let toggle = new("userdata-toggle");
    ancillaries_reads(&toggle, &world, &all, false).await;
    assert_same(&ancillaries_reads(&toggle, &world, "[]", true).await, &of("vanilla"), "toggled off");
    let a = world.arg(&["scenarios", "aOnly"]);
    assert_same(&ancillaries_reads(&toggle, &world, &a, true).await, &of("aOnly"), "toggled on");
}

// ---- Buildings --------------------------------------------------------------------------------------------------------

fn building_queries() -> Vec<String> {
    const EVERYTHING: &str = r#""includeHiddenInUi":true,"includeHiddenSets":true,"includeLevelsWithoutVariant":true,"includeRuinLevels":true,"includeUnbandedLevels":true,"includeOtherCultureChains":true,"includeChainsWithoutAvailability":true"#;
    let cultures = [None, Some("cul_emp"), Some("cul_dwf")];
    let culture_field = |culture: Option<&str>| culture.map_or(String::new(), |culture| format!(",\"culture\":\"{culture}\""));
    let mut queries = Vec::new();
    for region in ["region_a", "region_b"] {
        for culture in cultures {
            let base = format!(r#""campaign":"camp_main","region":"{region}"{}"#, culture_field(culture));
            queries.push(format!("{{{base}}}"));
            queries.push(format!("{{{base},{EVERYTHING}}}"));
        }
    }
    queries.push(r#"{"campaign":"camp_main","region":"region_a","culture":"cul_emp","subculture":"sub_emp","faction":"fac_emp","primaryBuilding":"a_2"}"#.into());
    for culture in cultures {
        queries.push(format!(r#"{{"mode":"horde","campaign":"camp_main","region":""{}}}"#, culture_field(culture)));
    }
    queries
}

fn cai_of(response: &Json) -> Json {
    let mut out = JsonObject::new();
    for key in ["rowsByTable", "superChain"] {
        if let Some(value) = response.get(key) {
            out.insert(key, value.clone());
        }
    }
    Json::Obj(out)
}

async fn buildings_reads(app: &App, world: &World, mods: &str, with_pending: bool) -> Json {
    let response = app.call("buildings_catalog", &with_mods(mods, &[])).await;
    assert_eq!(at(&response, &["success"]), &Json::Bool(true), "{}", response.to_json_string());
    let catalog = at(&response, &["catalog"]).clone();
    let queries = building_queries();
    let mut chains: Vec<String> = items(at(&catalog, &["chainKeys"])).iter().map(|chain| text(chain).to_string()).collect();
    chains.push("no_such_chain".into());
    let mut cai = JsonObject::new();
    for chain in &chains {
        let response = app.call("buildings_cai_rows", &with_mods(mods, &[("chainKey", &quoted(chain))])).await;
        cai.insert(chain.clone(), cai_of(&response));
    }
    let mut views = JsonObject::new();
    for query in &queries {
        let response = app.call("buildings_region_view", &with_mods(mods, &[("query", query)])).await;
        views.insert(query.clone(), without(&response, "catalog"));
    }
    let mut pending = JsonObject::new();
    if with_pending {
        for name in keys(at(&world.inputs, &["pending"])) {
            let rows = world.arg(&["pending", &name]);
            let mut state_views = JsonObject::new();
            let mut pending_catalog = None;
            for (_, query) in queries.iter().enumerate().filter(|(index, query)| index % 3 == 0 || query.contains("\"horde\"")) {
                let response = app.call("buildings_region_view", &with_mods(mods, &[("query", query), ("pendingRows", &rows)])).await;
                pending_catalog = pending_catalog.or_else(|| response.get("catalog").cloned());
                state_views.insert(query.clone(), without(&response, "catalog"));
            }
            let pending_catalog = match pending_catalog {
                Some(catalog) => catalog,
                None => at(&app.call("buildings_catalog", &with_mods(mods, &[("pendingRows", &rows)])).await, &["catalog"]).clone(),
            };
            let mut state_cai = JsonObject::new();
            for chain in ["chain_a", "no_such_chain"] {
                let args = with_mods(mods, &[("chainKey", &quoted(chain)), ("pendingRows", &rows)]);
                state_cai.insert(chain, cai_of(&app.call("buildings_cai_rows", &args).await));
            }
            pending.insert(
                name,
                object([("catalog", pending_catalog), ("views", Json::Obj(state_views)), ("cai", Json::Obj(state_cai))]),
            );
        }
    }
    let answer = object([("catalog", catalog), ("views", Json::Obj(views)), ("cai", Json::Obj(cai)), ("pending", Json::Obj(pending))]);
    normalised(world, &answer)
}

#[tokio::test]
async fn buildings_answers_are_the_golden_ones() {
    let world = World::load("buildings");
    let new = |user: &str| App::new(&world, user, &["db.pack", "local_en.pack", "ui2.pack"], "en", false);
    let mut results = Vec::new();
    for name in keys(at(&world.inputs, &["scenarios"])) {
        let mods = world.arg(&["scenarios", &name]);
        let app = new(&format!("userdata-{name}"));
        results.push((name.clone(), buildings_reads(&app, &world, &mods, name != "reversedInput").await));
    }
    assert_eq!(results.len(), 6);
    assert_scenarios(&results, "buildingsSyntheticGolden.json");

    let of = |name: &str| results.iter().find(|(found, _)| found == name).unwrap().1.clone();
    let all = world.arg(&["scenarios", "all"]);
    assert_same(&buildings_reads(&new("userdata-all"), &world, &all, true).await, &of("all"), "model cache hit");
    std::fs::remove_file(world.path("userdata-all/buildings/model-cache-wh3.bin")).unwrap();
    assert_same(&buildings_reads(&new("userdata-all"), &world, &all, true).await, &of("all"), "core cache hit");
    let toggle = new("userdata-toggle");
    buildings_reads(&toggle, &world, &all, false).await;
    assert_same(&buildings_reads(&toggle, &world, "[]", true).await, &of("vanilla"), "toggled off");
    let a = world.arg(&["scenarios", "aOnly"]);
    assert_same(&buildings_reads(&toggle, &world, &a, true).await, &of("aOnly"), "toggled on");
}

// ---- Unit viewer and Visuals units ------------------------------------------------------------------------------------

async fn unit_viewer_details(app: &App, session: &str, unit: &str) -> Json {
    let args = format!(r#"{{"sessionId":{},"unitKey":{}}}"#, quoted(session), quoted(unit));
    app.call("unit_viewer_details", &args).await
}

async fn unit_viewer_reads(app: &App, world: &World, mods: &str) -> Json {
    let catalog = app.call("unit_viewer_catalog", &with_mods(mods, &[])).await;
    let session = text(at(&catalog, &["sessionId"])).to_string();
    let mut units = JsonObject::new();
    let mut unit_keys = Vec::new();
    for group in items(at(&catalog, &["groups"])) {
        unit_keys.extend(items(at(group, &["units"])).iter().map(|unit| text(at(unit, &["key"])).to_string()));
    }
    unit_keys.push("no_such_unit".into());
    for unit in &unit_keys {
        if !units.contains_key(unit) {
            units.insert(unit.clone(), unit_viewer_details(app, &session, unit).await);
        }
    }
    let parts = app.call("visuals_unit_parts", &with_mods(mods, &[])).await;
    let expired = unit_viewer_details(app, "no-such-session", "u_inf").await;
    let answer = object([("catalog", without(&catalog, "sessionId")), ("units", Json::Obj(units)), ("parts", parts), ("expired", expired)]);
    map_strings(&normalised(world, &answer), &|text| text.replace(&session, "SESSION"))
}

#[tokio::test]
async fn unit_viewer_answers_are_the_golden_ones() {
    let world = World::load("unitViewer");
    let new = |user: &str| App::new(&world, user, &ANCILLARY_PACKS, "en", false);
    let mut results = Vec::new();
    for name in keys(at(&world.inputs, &["scenarios"])) {
        let mods = world.arg(&["scenarios", &name]);
        results.push((name.clone(), unit_viewer_reads(&new(&format!("userdata-{name}")), &world, &mods).await));
    }
    assert_eq!(results.len(), 7);
    assert_scenarios(&results, "unitViewerSyntheticGolden.json");

    let of = |name: &str| results.iter().find(|(found, _)| found == name).unwrap().1.clone();
    let all = world.arg(&["scenarios", "all"]);
    assert_same(&unit_viewer_reads(&new("userdata-all"), &world, &all).await, &of("all"), "warm");
    let toggle = new("userdata-toggle");
    unit_viewer_reads(&toggle, &world, &all).await;
    assert_same(&unit_viewer_reads(&toggle, &world, "[]").await, &of("vanilla"), "toggled off");
    let a = world.arg(&["scenarios", "aOnly"]);
    assert_same(&unit_viewer_reads(&toggle, &world, &a).await, &of("aOnly"), "toggled on");
}

#[tokio::test]
async fn visuals_unit_lists_are_the_golden_ones() {
    let world = World::load("visualsUnits");
    let mut results = Vec::new();
    for name in keys(at(&world.inputs, &["scenarios"])) {
        let mods = world.arg(&["scenarios", &name]);
        let user = format!("userdata-{name}");
        // the second run of a user data folder is served by the contribution cache
        for run in 0..if name == "all" { 2 } else { 1 } {
            let app = App::new(&world, &user, &ANCILLARY_PACKS, "en", false);
            let response = app.call("visuals_units_data", &with_mods(&mods, &[])).await;
            assert_eq!(response.get("success"), Some(&Json::Bool(true)), "{name}: {}", response.to_json_string());
            let mut units = items(at(&response, &["units"])).clone();
            for unit in &mut units {
                let origin = text(at(unit, &["originPackPath"]));
                let base = origin.rsplit(['/', '\\']).next().unwrap().to_lowercase();
                unit.as_obj_mut().unwrap().insert("originPackPath", Json::Str(base));
            }
            if run == 0 {
                results.push((name.clone(), Json::Arr(units)));
            } else {
                assert_same(&Json::Arr(units), &results.last().unwrap().1, "contribution cache");
            }
        }
    }
    assert_eq!(results.len(), 8);
    assert_scenarios(&results, "visualsUnitsSyntheticGolden.json");
}

// ---- Saved packs ------------------------------------------------------------------------------------------------------

struct PackedFile {
    name: String,
    data: Vec<u8>,
}

/// The files of a pack a save wrote (uncompressed, names in UTF-8), with its flags and bytes.
fn read_pack_files(path: &str) -> (Vec<u8>, i32, Vec<PackedFile>) {
    let pack = std::fs::read(path).unwrap_or_else(|error| panic!("{path}: {error}"));
    let int = |at: usize| i32::from_le_bytes(pack[at..at + 4].try_into().unwrap());
    let (flags, pack_index_size, count, file_index_size) = (int(4), int(12) as usize, int(16), int(20) as usize);
    let mut index = 28 + pack_index_size;
    let mut data = index + file_index_size;
    let mut files = Vec::new();
    for _ in 0..count {
        let size = int(index) as usize;
        index += 4 + if flags & 0x40 != 0 { 4 } else { 0 };
        assert_eq!(pack[index], 0, "compressed entry");
        index += 1;
        let end = index + pack[index..].iter().position(|byte| *byte == 0).unwrap();
        files.push(PackedFile { name: String::from_utf8_lossy(&pack[index..end]).into_owned(), data: pack[data..data + size].to_vec() });
        index = end + 1;
        data += size;
    }
    assert_eq!(data, pack.len(), "{path}: trailing bytes");
    (pack, flags, files)
}

/// What `readSavedPack` records of a pack, without the decoded rows: the hashes pin them.
fn saved_pack(path: &str) -> Json {
    let (mut pack, flags, files) = read_pack_files(path);
    let magic = String::from_utf8_lossy(&pack[..4]).into_owned();
    pack[24..28].fill(0);
    let short = |bytes: &[u8]| Json::Str(sha256_hex(bytes)[..32].to_string());
    object([
        ("magic", Json::Str(magic)),
        ("flags", Json::Num(f64::from(flags))),
        ("packSha", short(&pack)),
        ("files", Json::Arr(files.iter().map(|file| object([("name", Json::Str(file.name.clone())), ("sha", short(&file.data))])).collect())),
    ])
}

/// The golden without the decoded `version` and `rows` of its packed files.
fn without_rows(golden: &Json) -> Json {
    let mut out = golden.clone();
    for name in keys(golden) {
        let Some(case) = out.as_obj_mut().unwrap().get_mut(&name) else { continue };
        let Some(pack) = case.as_obj_mut().and_then(|case| case.get_mut("pack")) else { continue };
        let Some(Json::Arr(files)) = pack.as_obj_mut().unwrap().get_mut("files") else { continue };
        for file in files {
            let fields = file.as_obj_mut().unwrap();
            fields.remove("version");
            fields.remove("rows");
        }
    }
    out
}

/// `<root>` paths with forward slashes, as the saves goldens spell them.
fn portable_save(world: &World, value: &Json) -> Json {
    map_strings(value, &|text| text.replace(&world.root_text(), "<root>").replace('\\', "/"))
}

fn assert_saves(results: &JsonObject, golden_name: &str, cases: usize) {
    let expected = without_rows(&golden(golden_name));
    assert_eq!(results.keys().cloned().collect::<Vec<_>>(), keys(&expected), "{golden_name}: cases");
    assert_eq!(results.len(), cases, "{golden_name}: case count");
    for (name, result) in results.iter() {
        assert_equal(result, at(&expected, &[name]), &format!("{golden_name} {name}"));
    }
}

/// The `dataJson` / `nowMs` of a save: `{packName, packDirectory, ...data}`, then the rest of the arguments.
fn save_args(world: &World, name: &str, out: &str, data: &Json, more: &[(&str, &str)]) -> String {
    let mut payload = JsonObject::new();
    payload.insert("packName", Json::Str(name.into()));
    payload.insert("packDirectory", Json::Str(out.into()));
    for (key, value) in data.as_obj().unwrap().iter() {
        payload.insert(key.clone(), world.real(value));
    }
    args_of(&Json::Obj(payload), more)
}

fn args_of(payload: &Json, more: &[(&str, &str)]) -> String {
    let more: String = more.iter().map(|(key, value)| format!(",\"{key}\":{value}")).collect();
    format!(r#"{{"dataJson":{},"nowMs":1700000000000{more}}}"#, quoted(&payload.to_json_string()))
}

// ---- Skills -----------------------------------------------------------------------------------------------------------

async fn skills_request(app: &App, mods: &str) {
    app.call_text("skills_request_data", &with_mods(mods, &[])).await;
}

async fn skills_tree(app: &App, subtype: &str, index: usize) -> Json {
    app.call("skills_prefetch", &format!(r#"{{"subtype":{},"subtypeIndex":{index}}}"#, quoted(subtype))).await
}

/// `new_skill_set_st1_<timestamp>` as `new_skill_set_st1_T`.
fn without_timestamp(text: &str) -> String {
    let Some((head, tail)) = text.split_once("new_skill_set_st1_") else { return text.to_string() };
    let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return text.to_string();
    }
    format!("{head}new_skill_set_st1_T{}", without_timestamp(&tail[digits..]))
}

async fn skills_answers(app: &App, mods: &str) -> Json {
    skills_request(app, mods).await;
    let first = skills_tree(app, "wh_main_emp_karl_franz", 0).await;
    let sets = at(&first, &["subtypesToSet"]).clone();
    let mut trees = JsonObject::new();
    for subtype in keys(&sets) {
        for index in 0..items(at(&sets, &[&subtype])).len() {
            trees.insert(format!("{subtype}#{index}"), skills_tree(app, &subtype, index).await);
        }
    }
    let editor = app.call("skills_editor_data", "{}").await;
    // a staged set is an empty tree on the subtype's next index
    let staged_index = items(at(&sets, &["st1"])).len();
    app.call_text("skills_create_tree", &format!(r#"{{"subtype":"st1","enabledMods":{mods}}}"#)).await;
    let staged = skills_tree(app, "st1", staged_index).await;
    let answer = object([("trees", Json::Obj(trees)), ("editor", editor), ("staged", staged)]);
    map_strings(&answer, &|text| without_timestamp(&without_icon_generation(text)))
}

#[tokio::test]
async fn skills_answers_are_the_golden_ones() {
    let world = World::load("skills");
    let mut results = Vec::new();
    for name in keys(at(&world.inputs, &["scenarios"])) {
        let mods = world.arg(&["scenarios", &name]);
        let app = App::new(&world, &format!("userdata-{name}"), &ANCILLARY_PACKS, "en", false);
        results.push((name.clone(), skills_answers(&app, &mods).await));
    }
    assert_eq!(results.len(), 6);
    assert_scenarios(&results, "skillsSyntheticGolden.json");
}

#[tokio::test]
async fn skills_saves_write_the_golden_packs() {
    let world = World::load("skillsSaves");
    let mods = world.arg(&["mods"]);
    let out = world.path("out");
    std::fs::create_dir_all(&out).unwrap();
    let app = App::new(&world, "userdata", &ANCILLARY_PACKS, "en", false);
    skills_request(&app, &mods).await;
    let mut results = JsonObject::new();
    for case in items(at(&world.inputs, &["cases"])) {
        let name = text(at(case, &["name"]));
        let command = match text(at(case, &["channel"])) {
            "saveSkillsPack" => "save_skills_pack",
            "saveSkillsChanges" => "save_skills_changes",
            other => panic!("unknown channel {other}"),
        };
        app.set("moddersPrefix", case.get("prefix").cloned().unwrap_or(Json::Str(String::new())));
        let model = case.get("model").map(text);
        // "stale": the backend lost the handle's model. "none": there is no handle (a model call dropped it).
        if model.is_some() {
            app.backend.release_memory();
        }
        if model == Some("none") {
            app.call_text("skills_editor_data", "{}").await;
        }
        let answer = app.call(command, &save_args(&world, name, &out, at(case, &["data"]), &[])).await;
        let mut result = JsonObject::new();
        result.insert("answer", answer.clone());
        if model == Some("stale") {
            let editor = app.call("skills_editor_data", "{}").await;
            result.insert("handleDropped", Json::Bool(editor == Json::Null));
        }
        if answer.get("success") == Some(&Json::Bool(true)) {
            result.insert("pack", saved_pack(text(at(&answer, &["packPath"]))));
        }
        results.insert(name, portable_save(&world, &Json::Obj(result)));
        if model.is_some() {
            skills_request(&app, &mods).await;
        }
    }
    app.data_folder(&world, "");
    for command in [("saveSkillsPack", "save_skills_pack"), ("saveSkillsChanges", "save_skills_changes")] {
        let payload = object([("packName", Json::Str("x".into()))]);
        let answer = app.call(command.1, &args_of(&payload, &[])).await;
        results.insert(format!("{}_no_data_folder", command.0), portable_save(&world, &answer));
    }
    assert_saves(&results, "skillsSavesGolden.json", items(at(&world.inputs, &["cases"])).len() + 2);
}

#[tokio::test]
async fn skills_saves_report_a_missing_destination() {
    let world = World::load("skills");
    let app = App::new(&world, "userdata-save", &ANCILLARY_PACKS, "en", false);
    skills_request(&app, "[]").await;
    let common = r#""subtype":"st1","subtypeIndex":0,"edges":[],"generationTimestamp":"123""#;
    for (command, name, data) in [
        ("save_skills_pack", "saveSkillsPack.pack", format!(r#"{{{common},"nodes":[]}}"#)),
        (
            "save_skills_changes",
            "saveSkillsChanges.pack",
            format!(r#"{{{common},"overrideNodes":[{{"originalNodeKey":"node","characterSkillKey":"skill","tier":0,"indent":0}}],"newNodes":[],"replacedNodes":[],"deletedNodeKeys":[]}}"#),
        ),
    ] {
        let data = Json::parse(&data).unwrap();
        let missing = world.path("missing");
        let answer = app.call(command, &save_args(&world, name, &missing, &data, &[])).await;
        assert_eq!(answer.get("success"), Some(&Json::Bool(false)), "{command}");
        assert!(text(at(&answer, &["error"])).contains("Pack save failed"), "{}", answer.to_json_string());
        assert!(!std::path::Path::new(&missing).exists());
        let answer = app.call(command, &save_args(&world, name, &world.root_text(), &data, &[])).await;
        let pack = world.path(name);
        assert_eq!(answer.get("success"), Some(&Json::Bool(true)), "{}", answer.to_json_string());
        assert_eq!(text(at(&answer, &["packPath"])).replace('\\', "/"), pack.replace('\\', "/"));
        assert_eq!(&std::fs::read(pack).unwrap()[..4], b"PFH5");
    }
}

// ---- Technology -------------------------------------------------------------------------------------------------------

/// The Technology tests set `WHMM_TEST_TECH_UNIQUE_INDEX`, which the whole process shares.
static UNIQUE_INDEX: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn count_unique_indexes_from(first: u64) {
    std::env::set_var("WHMM_TEST_STATE", "1");
    std::env::set_var("WHMM_TEST_TECH_UNIQUE_INDEX", first.to_string());
}

const TECH_PACKS: [&str; 3] = ["db.pack", "local_en.pack", "local_fr.pack"];
const TECH_CATALOG_FIELDS: [&str; 3] = ["allTechnologies", "allTechnologyIcons", "allEffects"];

async fn tech_tree(app: &App, mods: &str, set: &str) -> Json {
    app.call("tech_tree", &with_mods(mods, &[("setKey", &quoted(set))])).await
}

async fn tech_reads(app: &App, mods: &str) -> Json {
    let sets = app.call("tech_node_sets", &with_mods(mods, &[])).await;
    let mut trees = JsonObject::new();
    let mut catalog = None;
    for set in items(&sets) {
        let key = text(at(set, &["key"]));
        let mut tree = tech_tree(app, mods, key).await;
        if tree == Json::Null {
            continue;
        }
        if TECH_CATALOG_FIELDS.iter().any(|field| tree.get(field).is_some()) {
            let mut fields = JsonObject::new();
            for field in TECH_CATALOG_FIELDS {
                if let Some(value) = tree.as_obj_mut().unwrap().remove(field) {
                    fields.insert(field, value);
                }
            }
            catalog = Some(Json::Obj(fields));
        }
        trees.insert(key, tree);
    }
    let catalog = match catalog {
        Some(catalog) => catalog,
        None => app.call("tech_catalog", &with_mods(mods, &[])).await,
    };
    // the Vitest harness records this answer unparsed
    let missing = Json::Str(app.call_text("tech_tree", &with_mods(mods, &[("setKey", "\"no_such_set\"")])).await);
    let answer = object([("sets", sets), ("trees", Json::Obj(trees)), ("catalog", catalog), ("missing", missing)]);
    map_strings(&answer, &|text| without_icon_generation(text))
}

/// The schema fields of a table version of the repository's schema.
fn table_version(table: &str, version: i32) -> whmm_core::db::DbVersion {
    static SCHEMA: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    let schema = SCHEMA.get_or_init(|| {
        let packed = std::fs::read(schema_dir().join("schema_wh3.json.zst")).unwrap();
        serde_json::from_slice(&whmm_core::zstd_codec::decompress(&packed).unwrap()).unwrap()
    });
    let found = schema["definitions"][table].as_array().unwrap().iter().find(|found| found["version"] == version);
    serde_json::from_value(found.unwrap_or_else(|| panic!("no schema {version} for {table}")).clone()).unwrap()
}

/// The `unique_index` values in the tables of a written pack.
fn unique_indexes(path: &str) -> Vec<u64> {
    let mut found = Vec::new();
    for file in read_pack_files(path).2 {
        let Some(table) = file.name.strip_prefix("db\\").and_then(|rest| rest.split('\\').next()) else { continue };
        let version = if file.data.starts_with(&[0xfc, 0xfd, 0xfe, 0xff]) {
            i32::from_le_bytes(file.data[4..8].try_into().unwrap())
        } else {
            0
        };
        let schema = table_version(table, version);
        let Some(column) = schema.fields.iter().position(|field| field.name == "unique_index") else { continue };
        let parsed = whmm_core::db::parse_db_table(&file.data, &schema).unwrap();
        for row in &parsed.rows {
            let cell = row.iter().find(|cell| cell.field_index == column).unwrap();
            found.push(i32::from_le_bytes(file.data[cell.range.clone()].try_into().unwrap()) as u64);
        }
    }
    found
}

/// Each written file's name and content hash, and the rows of its loc files as `key=text`.
fn written_summary(path: &str) -> Json {
    let (_, _, files) = read_pack_files(path);
    let mut hashes: Vec<String> = files.iter().map(|file| format!("{}={}", file.name, sha256_hex(&file.data))).collect();
    hashes.sort();
    let locs = files.iter().filter(|file| file.name.ends_with(".loc")).map(|file| {
        let data = &file.data;
        let mut at = 14;
        let read = |at: &mut usize| {
            let units = usize::from(u16::from_le_bytes(data[*at..*at + 2].try_into().unwrap()));
            let text: Vec<u16> = data[*at + 2..*at + 2 + units * 2].chunks(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
            *at += 2 + units * 2;
            String::from_utf16_lossy(&text)
        };
        let rows = (0..i32::from_le_bytes(data[10..14].try_into().unwrap())).map(|_| {
            let row = format!("{}={}", read(&mut at), read(&mut at));
            at += 1;
            Json::Str(row)
        });
        Json::Arr(rows.collect())
    });
    let pack = std::path::Path::new(path).file_name().unwrap().to_string_lossy().into_owned();
    Json::Arr(vec![object([
        ("pack", Json::Str(pack)),
        ("files", Json::Arr(hashes.into_iter().map(Json::Str).collect())),
        ("locs", Json::Arr(locs.collect())),
    ])])
}

/// The `saves` flow of `techNativeSynthetic`: changes, a cloned set, the same set, a new set and a save over a lost model.
async fn tech_saves(app: &App, world: &World, mods: &str) -> Json {
    let sent = items(at(&world.inputs, &["saves"]));
    assert_eq!(sent.len(), 5);
    let mut next = 1000;
    count_unique_indexes_from(next);
    let mut results = JsonObject::new();
    for (name, entry) in ["changes", "cloneSet", "sameSet", "newSet", "lost_model"].into_iter().zip(sent) {
        let command = match text(at(entry, &["channel"])) {
            "saveTechnologyPack" => "save_technology_pack",
            "saveTechnologyChanges" => "save_technology_changes",
            other => panic!("unknown channel {other}"),
        };
        let data = world.real(at(entry, &["data"]));
        let model_key = with_mods(mods, &[]);
        if matches!(name, "changes" | "cloneSet") {
            app.call_text("tech_model_key", &model_key).await;
            let mut missing = data.clone();
            let folder = world.path("out/missing");
            missing.as_obj_mut().unwrap().insert("packDirectory", Json::Str(folder.clone()));
            let answer = app.call(command, &args_of(&missing, &[("mods", mods)])).await;
            assert!(text(at(&answer, &["error"])).contains("Pack save failed"), "{}", answer.to_json_string());
            assert!(!std::path::Path::new(&folder).exists());
        }
        if name == "lost_model" {
            app.call_text("tech_model_key", &model_key).await;
            app.backend.release_memory();
        }
        let answer = app.call(command, &args_of(&data, &[("mods", mods)])).await;
        if name == "lost_model" {
            assert_eq!(answer.get("success"), Some(&Json::Bool(true)), "{}", answer.to_json_string());
            assert_eq!(text(at(&answer, &["packName"])), "lost_model.pack");
            continue;
        }
        let written = if answer.get("success") == Some(&Json::Bool(true)) {
            let path = text(at(&answer, &["packPath"]));
            next = unique_indexes(path).into_iter().map(|used| used + 1).fold(next, u64::max);
            std::env::set_var("WHMM_TEST_TECH_UNIQUE_INDEX", next.to_string());
            written_summary(path)
        } else {
            Json::Arr(Vec::new())
        };
        results.insert(name, object([("answer", without(&answer, "packPath")), ("written", written)]));
    }
    map_strings(&Json::Obj(results), &|text| without_icon_generation(text))
}

#[tokio::test]
async fn technology_answers_and_saves_are_the_golden_ones() {
    let _turn = UNIQUE_INDEX.lock().await;
    let world = World::load("tech");
    let mut results = Vec::new();
    for name in keys(at(&world.inputs, &["scenarios"])) {
        let scenario = at(&world.inputs, &["scenarios", &name]);
        let app = App::new(&world, &format!("userdata-{name}"), &TECH_PACKS, text(at(scenario, &["language"])), at(scenario, &["english"]).is_truthy());
        results.push((name.clone(), tech_reads(&app, &world.arg(&["scenarios", &name, "mods"])).await));
    }
    assert_eq!(results.len(), 8);
    let new = |user: &str| App::new(&world, user, &TECH_PACKS, "en", false);
    let all = world.arg(&["scenarios", "all", "mods"]);
    let of_all = results.iter().find(|(name, _)| name == "all").unwrap().1.clone();
    assert_same(&tech_reads(&new("userdata-all"), &all).await, &of_all, "warm");

    std::fs::create_dir_all(world.path("out")).unwrap();
    // the mods of the saves are a and b
    let mods = world.arg(&["scenarios", "french", "mods"]);
    let saves_app = new("userdata-saves");
    results.push(("saves".into(), tech_saves(&saves_app, &world, &mods).await));
    let before = tech_reads(&new("userdata-saves2"), &mods).await;
    assert_same(&tech_reads(&saves_app, &mods).await, &before, "after the saves");

    // the saves are compared without key order (`toEqual`), the reads with it
    let expected = golden("techSyntheticGolden.json");
    let mut names: Vec<String> = results.iter().map(|(name, _)| name.clone()).collect();
    let mut golden_names = keys(&expected);
    names.sort();
    golden_names.sort();
    assert_eq!(names, golden_names);
    for (name, result) in &results {
        assert_same(result, at(&expected, &[name]), &format!("tech {name}"));
    }
}

#[tokio::test]
async fn technology_saves_write_the_golden_packs() {
    let _turn = UNIQUE_INDEX.lock().await;
    let world = World::load("techSaves");
    let mods = world.arg(&["mods"]);
    let out = world.path("out-golden");
    std::fs::create_dir_all(&out).unwrap();
    let app = App::new(&world, "userdata", &TECH_PACKS, "en", false);
    tech_tree(&app, &mods, "set_a").await;
    let mut results = JsonObject::new();
    for case in items(at(&world.inputs, &["cases"])) {
        let name = text(at(case, &["name"]));
        let command = match text(at(case, &["channel"])) {
            "saveTechnologyPack" => "save_technology_pack",
            "saveTechnologyChanges" => "save_technology_changes",
            other => panic!("unknown channel {other}"),
        };
        app.set("moddersPrefix", case.get("prefix").cloned().unwrap_or(Json::Str(String::new())));
        count_unique_indexes_from(case.get("uniqueIndexBase").map_or(1000, |base| base.to_js_string().parse().unwrap()));
        let answer = app.call(command, &save_args(&world, name, &out, at(case, &["data"]), &[("mods", &mods)])).await;
        let mut result = JsonObject::new();
        result.insert("answer", answer.clone());
        if answer.get("success") == Some(&Json::Bool(true)) {
            result.insert("pack", saved_pack(text(at(&answer, &["packPath"]))));
        }
        results.insert(name, portable_save(&world, &Json::Obj(result)));
    }
    app.data_folder(&world, "");
    for command in [("saveTechnologyPack", "save_technology_pack"), ("saveTechnologyChanges", "save_technology_changes")] {
        let payload = object([("packName", Json::Str("x".into()))]);
        let answer = app.call(command.1, &args_of(&payload, &[("mods", &mods)])).await;
        results.insert(format!("{}_no_data_folder", command.0), portable_save(&world, &answer));
    }
    assert_saves(&results, "techSavesGolden.json", items(at(&world.inputs, &["cases"])).len() + 2);
}

// ---- Unit viewer assets -------------------------------------------------------------------------------------------------

/// One `whmm://` request as `unitViewerAssetsTsGolden` records it; `as_dds`: a 200 is compared by its decoded pixels.
async fn fetch_record(app: &App, url: &str, as_dds: bool) -> Json {
    use super::assets::AssetReply;
    let path_and_query = format!("/{}", url.strip_prefix("whmm://").unwrap_or(url));
    let (path, query) = path_and_query.split_once('?').map_or((path_and_query.as_str(), None), |(path, query)| (path, Some(query)));
    let reply = crate::app::asset_url::serve_path(&app.backend.app(), path, query).await;
    let (status, mime, cache, body) = match reply {
        AssetReply::Bytes { body, mime, cache_control } => (200.0, Some(mime), Some(cache_control), body.into_vec()),
        AssetReply::NotFound => (404.0, None, None, Vec::new()),
        AssetReply::Failed(_) => (500.0, None, None, Vec::new()),
        AssetReply::File { .. } => panic!("{url}: a file answer"),
    };
    let text_or_null = |value: Option<String>| value.map_or(Json::Null, Json::Str);
    let mut record = JsonObject::new();
    record.insert("status", Json::Num(status));
    record.insert("contentType", text_or_null(mime));
    record.insert("cacheControl", text_or_null(cache.map(str::to_owned)));
    if status == 200.0 && as_dds {
        let (width, height, rgba) = whmm_features::esf_map::dds::decode_png_rgba(&body).unwrap();
        record.insert("rgbaSha256", Json::Str(sha256_hex(&rgba)));
        record.insert("width", Json::Num(width as f64));
        record.insert("height", Json::Num(height as f64));
    } else {
        record.insert("bytes", Json::Num(body.len() as f64));
        record.insert("sha256", Json::Str(sha256_hex(&body)));
        if status == 200.0 && body.len() <= 120 {
            record.insert("bodyText", Json::Str(String::from_utf8_lossy(&body).into_owned()));
        }
    }
    Json::Obj(record)
}

/// What is compared: not the PNG bytes of a DDS (`info`), the TypeScript's own log text or its read counts; `resolved`
/// is a set.
fn compared(value: &Json) -> Json {
    match value {
        Json::Arr(list) => Json::Arr(list.iter().map(compared).collect()),
        Json::Obj(fields) => {
            let mut out = JsonObject::new();
            for (key, item) in fields.iter() {
                match (key.as_str(), item) {
                    ("info" | "logged" | "reads" | "coldReads", _) => {}
                    ("resolved", Json::Arr(list)) => {
                        let mut list = list.clone();
                        list.sort_by_key(Json::to_js_string);
                        out.insert(key.clone(), Json::Arr(list));
                    }
                    _ => {
                        out.insert(key.clone(), compared(item));
                    }
                }
            }
            Json::Obj(out)
        }
        other => other.clone(),
    }
}

/// `encodeURIComponent`.
fn encoded(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn unit_asset_url(session: &str, path: &str) -> String {
    format!("whmm://unit-asset/{}/{}", encoded(session), encoded(&path.replace('/', "\\").to_lowercase()))
}

async fn assets_catalog(app: &App, mods: &str) -> String {
    let answer = app.call("unit_viewer_catalog", &with_mods(mods, &[])).await;
    assert_eq!(answer.get("success"), Some(&Json::Bool(true)), "{}", answer.to_json_string());
    text(at(&answer, &["sessionId"])).to_string()
}

async fn prewarm(app: &App, session: &str, paths: &[&str]) -> Json {
    let paths = Json::Arr(paths.iter().map(|path| Json::Str((*path).into())).collect());
    let args = format!(r#"{{"sessionId":{},"assetPaths":{}}}"#, quoted(session), paths.to_json_string());
    app.call("prewarm_unit_viewer_assets", &args).await
}

/// `{success, error, resolved, resolvedSorted}` of a prewarm answer.
async fn prewarm_summary(app: &App, session: &str, paths: &[&str]) -> Json {
    let answer = prewarm(app, session, paths).await;
    let mut out = JsonObject::new();
    for key in ["success", "error", "resolved"] {
        if let Some(value) = answer.get(key) {
            out.insert(key, value.clone());
        }
    }
    if let Some(Json::Arr(resolved)) = answer.get("resolved") {
        let mut sorted = resolved.clone();
        // ASCII paths: the order of JavaScript's comparison
        sorted.sort_by_key(Json::to_js_string);
        out.insert("resolvedSorted", Json::Arr(sorted));
    }
    Json::Obj(out)
}

/// The protocol, details, prewarm and session cap sections of `unitViewerAssetsTsGolden`, against `ts` with the
/// `expectedRust` overrides. Its eviction and concurrency sections compare only statuses and bytes there; the cache
/// behaviour is in `visuals_session/uv_assets_tests.rs`.
#[tokio::test]
async fn unit_viewer_assets_answer_as_the_golden_does() {
    let world = World::load("unitViewerAssets");
    let vanilla: Vec<String> = items(at(&world.inputs, &["vanillaPackNames"])).iter().map(|name| text(name).to_string()).collect();
    let vanilla: Vec<&str> = vanilla.iter().map(String::as_str).collect();
    let clean_mods = world.arg(&["scenarios", "clean"]);
    let damaged_mods = world.arg(&["scenarios", "damaged"]);
    let mut users = 0;
    let mut new = || {
        users += 1;
        App::new(&world, &format!("userdata-{users}"), &vanilla, "en", false)
    };
    let golden = golden("unitViewerAssetsSyntheticGolden.json");
    let mut expected = at(&golden, &["ts"]).clone();
    let mut overrides = 0;
    for (key, value) in at(&golden, &["expectedRust", "overrides"]).as_obj().unwrap().iter() {
        let mut parts = key.split('/');
        let (section, session, id) = (parts.next().unwrap(), parts.next().unwrap(), parts.next().unwrap());
        let section = expected.as_obj_mut().unwrap().get_mut(section).unwrap();
        let session = section.as_obj_mut().unwrap().get_mut(session).unwrap();
        session.as_obj_mut().unwrap().insert(id, at(value, &["value"]).clone());
        overrides += 1;
    }
    assert_eq!(overrides, 44);

    // protocol
    let app = new();
    let sessions = [("clean", assets_catalog(&app, &clean_mods).await), ("damaged", assets_catalog(&app, &damaged_mods).await)];
    let mut cases: Vec<(String, String)> = items(at(&world.inputs, &["protocol"]))
        .iter()
        .map(|case| (text(at(case, &["id"])).to_string(), text(at(case, &["url"])).to_string()))
        .collect();
    // the two malformed escapes the commands test leaves out
    cases.push(("malformed_escape".into(), "whmm://unit-asset/SID/%E0%A4%A".into()));
    cases.push(("malformed_escape_in_session".into(), format!("whmm://unit-asset/%E0%A4%A/{}", encoded("ui\\golden\\icon_all.png"))));
    for (label, session) in &sessions {
        let section = at(&expected, &["protocol", label]);
        let mut ids: Vec<&str> = cases.iter().map(|(id, _)| id.as_str()).collect();
        let mut golden_ids = keys(section);
        ids.sort();
        golden_ids.sort();
        assert_eq!(ids, golden_ids, "protocol cases");
        // the second pass of the clean session is served from the cache
        for pass in 0..if *label == "clean" { 2 } else { 1 } {
            for (id, url) in &cases {
                let want = at(section, &[id]);
                let got = fetch_record(&app, &url.replace("SID", session), want.get("rgbaSha256").is_some()).await;
                assert_equal(&got, &compared(want), &format!("protocol {label} {id} pass {pass}"));
            }
        }
    }

    // details
    let app = new();
    let sessions = [("clean", assets_catalog(&app, &clean_mods).await), ("damaged", assets_catalog(&app, &damaged_mods).await)];
    let details = |session: String, unit: &'static str, labels: &[(&str, String)]| {
        let labels: Vec<(String, String)> = labels.iter().map(|(label, id)| (label.to_string(), id.clone())).collect();
        let app = &app;
        async move {
            let answer = unit_viewer_details(app, &session, unit).await;
            let mut out = JsonObject::new();
            out.insert("success", at(&answer, &["success"]).clone());
            if let Some(error) = answer.get("error") {
                out.insert("error", error.clone());
            }
            if let Some(key) = answer.get("unit").and_then(|unit| unit.get("key")) {
                out.insert("unitKey", key.clone());
            }
            if at(&answer, &["success"]) == &Json::Bool(true) {
                let mut icons = JsonObject::new();
                if let Some(Json::Obj(urls)) = answer.get("icons") {
                    for (icon, url) in urls.iter() {
                        let url = text(url);
                        let response = fetch_record(app, url, false).await;
                        let shown = labels.iter().fold(url.to_string(), |url, (label, id)| url.replace(&encoded(id), &format!("S:{label}")));
                        icons.insert(icon.clone(), object([("url", Json::Str(shown)), ("response", response)]));
                    }
                }
                out.insert("icons", Json::Obj(icons));
            }
            Json::Obj(out)
        }
    };
    for (label, session) in &sessions {
        for unit in ["u_inf", "u_lord", "u_dummy", "no_such_unit"] {
            let got = details(session.clone(), unit, &sessions).await;
            assert_equal(&got, &compared(at(&expected, &["details", label, unit])), &format!("details {label} {unit}"));
        }
    }
    let got = details("no-such-session".into(), "u_inf", &sessions).await;
    assert_equal(&got, &compared(at(&expected, &["details", "clean", "unknown_session"])), "details unknown session");

    // prewarm
    let app = new();
    let clean = assets_catalog(&app, &clean_mods).await;
    let damaged = assets_catalog(&app, &damaged_mods).await;
    let list: Vec<String> = items(at(&world.inputs, &["prewarm"])).iter().map(|path| text(path).to_string()).collect();
    let list: Vec<&str> = list.iter().map(String::as_str).collect();
    let across = ["ui\\golden\\across.png", "UI\\Golden\\Across.PNG", "ui/golden/across.png"];
    let by_mods = ["ui\\golden\\icon_all.png", "ui\\golden\\icon_only_a1.png"];
    let vanilla_only = ["ui\\golden\\icon_vanilla_only.png"];
    let missing = ["ui\\golden\\missing.png"];
    let check = |session: &str, got: Json, id: &str| {
        assert_equal(&compared(&got), &compared(at(&expected, &["prewarm", session, id])), &format!("prewarm {session} {id}"));
    };
    check("clean", prewarm_summary(&app, &clean, &list).await, "full");
    let mut responses = Vec::new();
    for path in ["ui\\golden\\icon_all.png", "ui\\golden\\cand_png", "ui\\golden\\dds\\bc1.dds"] {
        responses.push(fetch_record(&app, &unit_asset_url(&clean, path), path.ends_with(".dds")).await);
    }
    check("clean", object([("responses", Json::Arr(responses))]), "protocolAfterPrewarm");
    check("clean", prewarm_summary(&app, &clean, &list).await, "again");
    check("clean", prewarm_summary(&app, &clean, &across).await, "duplicate_spellings");
    check("clean", prewarm_summary(&app, &clean, &[]).await, "empty_list");
    check("clean", prewarm_summary(&app, &clean, &[]).await, "undefined_list");
    check("clean", prewarm_summary(&app, "no-such-session", &by_mods[..1]).await, "unknown_session");
    check("damaged", prewarm_summary(&app, &damaged, &list).await, "full");
    check("damaged", prewarm_summary(&app, &damaged, &by_mods).await, "answered_by_mods");
    check("damaged", prewarm_summary(&app, &damaged, &vanilla_only).await, "vanilla_only");
    check("damaged", prewarm_summary(&app, &damaged, &missing).await, "missing_only");
    check("clean", prewarm_summary(&app, &clean, &by_mods).await, "answered_by_mods");
    check("clean", prewarm_summary(&app, &clean, &vanilla_only).await, "vanilla_only");
    check("clean", prewarm_summary(&app, &clean, &missing).await, "missing_only");
    assert_eq!(keys(at(&expected, &["prewarm", "clean"])).len(), 10);
    assert_eq!(keys(at(&expected, &["prewarm", "damaged"])).len(), 4);

    // session cap: a third catalog expires the oldest created
    let app = new();
    let mut ids = vec![assets_catalog(&app, &clean_mods).await, assets_catalog(&app, &clean_mods).await];
    let state_of = |session: String| {
        let app = &app;
        async move {
            let details = unit_viewer_details(app, &session, "u_inf").await;
            let warmed = prewarm(app, &session, &["ui\\golden\\icon_all.png"]).await;
            let response = fetch_record(app, &unit_asset_url(&session, "ui\\golden\\icon_all.png"), false).await;
            let pick = |from: &Json, names: &[&str]| {
                let mut out = JsonObject::new();
                for name in names {
                    if let Some(value) = from.get(name) {
                        out.insert(*name, value.clone());
                    }
                }
                Json::Obj(out)
            };
            object([
                ("details", pick(&details, &["success", "error"])),
                ("prewarm", pick(&warmed, &["success", "error", "resolved"])),
                ("protocol", at(&response, &["status"]).clone()),
            ])
        }
    };
    for (step, more) in [("twoSessions", false), ("afterThird", true), ("afterFourth", true)] {
        if more {
            ids.push(assets_catalog(&app, &clean_mods).await);
        }
        let mut states = Vec::new();
        for id in &ids {
            states.push(state_of(id.clone()).await);
        }
        assert_equal(&Json::Arr(states), &compared(at(&expected, &["sessionCap", step])), step);
    }
}
