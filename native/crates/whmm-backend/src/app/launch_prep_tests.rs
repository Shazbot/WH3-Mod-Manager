// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Tests of the T6a2 pack preparation (`launch_prep.rs`) through `start_game` against the T6-0 fake game, with the
//! recorded Electron baseline (`test/launch-baseline/windows-electron-4248e2e1.json`) as the golden where it has the
//! case. Fixtures are built in a disposable game folder; nothing here starts the real game or Steam.
use super::*;
use crate::launch_packs;
use std::collections::BTreeSet;
use whmm_core::db::{self, CellValue, DbHeader, DbVersion, Schema};
use whmm_core::pack::{
    PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES,
};
use whmm_core::pack_write::{write_pack_sorted, PackType, PackWriteEntry};
use whmm_core::sha256::sha256_hex;

pub(super) fn repo(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join(path)
}

pub(super) fn schema_wh3() -> Schema {
    Schema::load_zst(repo("schema/schema_wh3.json.zst")).expect("the bundled wh3 schema")
}

/// The bundled schema where the facts of the fixture look for it (`<userData>/schema`).
pub(super) fn install_schema(fixture: &Fixture) {
    let dir = fixture.root.join("userdata").join("schema");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(
        repo("schema/schema_wh3.json.zst"),
        dir.join("schema_wh3.json.zst"),
    )
    .unwrap();
}

pub(super) fn write_pack(path: &Path, entries: Vec<(&str, Vec<u8>)>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let files = entries
        .into_iter()
        .map(|(name, bytes)| PackWriteEntry::buffer(name, bytes, false))
        .collect();
    write_pack_sorted(
        &path.to_string_lossy(),
        PackGame::Wh3,
        files,
        &[],
        PackType::Mod,
    )
    .unwrap();
}

/// With `WHMM_KEEP_PACKS=<dir>` the generated packs are kept there, to run the headless `pack validate` on them.
pub(super) fn keep(path: &Path, as_name: &str) {
    if let Some(dir) = std::env::var_os("WHMM_KEEP_PACKS") {
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(Path::new(&dir).join(as_name), std::fs::read(path).unwrap()).unwrap();
    }
}

fn user_file(fixture: &Fixture, relative: &str) -> PathBuf {
    fixture.root.join("userdata").join(relative)
}

/// A launch env that retries the locked option pack quickly.
pub(super) fn env_of(fixture: &Fixture) -> LaunchEnv {
    LaunchEnv {
        option_pack_retry_delay: Duration::from_millis(10),
        ..fixture.env()
    }
}

/// Mod list text and log lines in the golden's shape (`<fixture>`, `<userData>`, forward slashes).
pub(super) fn normal(fixture: &Fixture, text: &str) -> String {
    fixture
        .normalise(text)
        .replace("<fixture>/userdata", "<userData>")
}

pub(super) fn golden_text(text: &str) -> String {
    text.replace("\\\\", "/").replace('\\', "/")
}

fn golden_user_file(case: &Value, path: &str) -> (u64, String) {
    let entry = case["artifacts"]["after"]["userData"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["path"] == path)
        .unwrap_or_else(|| panic!("the golden has no {path}"));
    (
        entry["bytes"].as_u64().unwrap(),
        entry["sha256"].as_str().unwrap().to_owned(),
    )
}

pub(super) fn pack_entry(path: &Path, name: &str) -> Option<Vec<u8>> {
    let reader = PackReader::open(
        &path.to_string_lossy(),
        PackGame::Wh3,
        DEFAULT_MAX_INDEX_BYTES,
    )
    .ok()?;
    let index = reader
        .index()
        .entries
        .iter()
        .position(|entry| entry.name == name)?;
    reader
        .read_payload(index, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES)
        .ok()
}

pub(super) fn permissions_version(schema: &Schema) -> DbVersion {
    schema
        .versions("units_custom_battle_permissions_tables")
        .unwrap()
        .iter()
        .find(|version| version.version == 11)
        .expect("permissions table version 11")
        .clone()
}

/// A permissions table of the bundled version: `(faction, unit, general)` rows.
pub(super) fn permissions_table(version: &DbVersion, rows: &[(&str, &str, bool)]) -> Vec<u8> {
    let rows: Vec<Vec<CellValue>> = rows
        .iter()
        .map(|(faction, unit, general)| {
            version
                .fields
                .iter()
                .map(|field| match (field.name.as_str(), &field.field_type) {
                    ("faction", _) => CellValue::StringU8((*faction).to_owned()),
                    ("unit", _) => CellValue::StringU8((*unit).to_owned()),
                    ("general_unit", _) => CellValue::Boolean(u8::from(*general)),
                    ("siege_unit_attacker" | "siege_unit_defender", _) => CellValue::Boolean(1),
                    (_, db::FieldType::Boolean) => CellValue::Boolean(0),
                    (_, db::FieldType::OptionalStringU8) => CellValue::OptionalStringU8(None),
                    (_, db::FieldType::StringU8) => CellValue::StringU8(String::new()),
                    other => panic!("unexpected permissions field {other:?}"),
                })
                .collect()
        })
        .collect();
    let header = DbHeader {
        preamble: None,
        guid: None,
        version: Some(11),
        table_flag: 1,
    };
    db::encode_db_table(&header, version, &rows).unwrap()
}

/// `(unit, general_unit)` of every row of a permissions table.
pub(super) fn permissions_rows(version: &DbVersion, bytes: &[u8]) -> Vec<(String, bool)> {
    let table = db::parse_db_table(bytes, version).unwrap();
    let unit = version
        .fields
        .iter()
        .position(|f| f.name == "unit")
        .unwrap();
    let general = version
        .fields
        .iter()
        .position(|f| f.name == "general_unit")
        .unwrap();
    table
        .rows
        .iter()
        .map(|row| {
            let name = match &row[unit].value {
                CellValue::StringU8(text) => text.clone(),
                other => panic!("{other:?}"),
            };
            (name, row[general].value == CellValue::Boolean(1))
        })
        .collect()
}

pub(super) const PERMISSIONS: &str = "db\\units_custom_battle_permissions_tables\\";

pub(super) fn vanilla_packs(fixture: &Fixture, db_pack: Vec<(&str, Vec<u8>)>) {
    write_pack(&fixture.data.join("data.pack"), vec![]);
    write_pack(&fixture.data.join("data_script.pack"), vec![]);
    write_pack(&fixture.data.join("db.pack"), db_pack);
}

pub(super) fn mod_at(name: &str, dir: &Path, load_order: Option<u32>) -> Value {
    let mut value = mod_json(name, dir, true, false);
    if let Some(order) = load_order {
        value["loadOrder"] = json!(order);
    }
    value
}

// ---------------------------------------------------------------------------------------------------------------
// Pure pieces

#[test]
fn unsupported_options_are_switched_off_per_game_like_the_table_in_supported_games_ts() {
    let source = std::fs::read_to_string(repo("src/supportedGames.ts")).unwrap();
    let block = source
        .split("export const gameToSupportedGameOptions")
        .nth(1)
        .and_then(|rest| rest.split("};").next())
        .unwrap();
    let mut seen = 0;
    for entry in block.split("],") {
        let Some((game, list)) = entry.split_once(": [") else {
            continue;
        };
        let game = game.trim().trim_start_matches("= {").trim();
        let game = game
            .rsplit(|c: char| c.is_whitespace() || c == '{')
            .next()
            .unwrap();
        let listed: BTreeSet<String> = list
            .split(',')
            .map(|name| name.trim().trim_matches('"').to_owned())
            .filter(|name| !name.is_empty() && !name.ends_with(']'))
            .collect();
        let ours: BTreeSet<String> = games::supported_game_options(game)
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert_eq!(
            ours,
            listed
                .iter()
                .map(|n| n.trim_end_matches(']').to_owned())
                .collect(),
            "{game}"
        );
        seen += 1;
    }
    assert!(seen >= 9, "parsed {seen} games");
    let options = json!({ "isMakeUnitsGeneralsEnabled": true, "isScriptLoggingEnabled": true, "isClosedOnPlay": true });
    let mut options = LaunchOptions::from_json(&Json::parse(&options.to_string()).unwrap());
    options.strip_unsupported("attila");
    assert!(!options.units_as_generals);
    assert!(options.script_logging);
    assert!(options.closed_on_play, "only the supported options are touched");
    for (_, key) in games::SUPPORTED_GAME_OPTIONS {
        assert!(options.supported_switch(key).is_some(), "{key}");
    }
}

#[test]
fn a_replaced_modding_pack_takes_the_overwrites_and_flow_options_of_its_source() {
    let mut options = Json::parse(
        &json!({
            "packDataOverwrites": { "src": [1], "gen": [9], "other": [2] },
            "userFlowOptions": { "src": { "a": 1 } },
        })
        .to_string(),
    )
    .unwrap();
    for key in ["packDataOverwrites", "userFlowOptions"] {
        let map = options.as_obj_mut().and_then(|object| object.get_mut(key));
        prep::rekey_option_map(map, "src", "gen");
    }
    let options: Value = serde_json::from_str(&options.to_json_string()).unwrap();
    // The generated pack keeps what it had; a missing one gets the source's; the source is gone.
    assert_eq!(
        options["packDataOverwrites"],
        json!({ "gen": [9], "other": [2] })
    );
    assert_eq!(options["userFlowOptions"], json!({ "gen": { "a": 1 } }));
}

#[test]
fn the_lua_socket_loader_script_matches_the_typescript() {
    let golden: Value = serde_json::from_slice(
        &std::fs::read(repo("test/launch-baseline/lua-socket-loader-golden.json")).unwrap(),
    )
    .unwrap();
    for case in golden["cases"].as_array().unwrap() {
        assert_eq!(
            prep::lua_socket_loader_script(case["dll"].as_str().unwrap(), LaunchPlatform::Direct),
            case["script"].as_str().unwrap()
        );
    }
    // Linux hands the game a Wine path (`test/luaSocket.node.test.ts`). The path is resolved first, as `path.resolve`
    // does, so a Unix path only reads as one on Unix (the only place this platform occurs).
    if cfg!(unix) {
        assert!(prep::lua_socket_loader_script(
            "/home/u/luaSocket/x/WH3LuaSocketLate.dll",
            LaunchPlatform::Linux
        )
        .contains(r#"local dll_path="Z:\\home\\u\\luaSocket\\x\\WH3LuaSocketLate.dll""#));
    }
}

#[test]
fn the_lua_socket_dll_is_copied_by_hash_and_a_missing_one_is_named() {
    let dir = temp_dir("luadll");
    let source = dir.join("src.dll");
    std::fs::write(&source, "dll-bytes").unwrap();
    let hash = sha256_hex(b"dll-bytes");
    let first = prep::ensure_game_dll(&dir.join("appData"), &source, "luaSocket", "WH3LuaSocketLate.dll", "LuaSocket").unwrap();
    assert_eq!(
        first,
        dir.join("appData/luaSocket")
            .join(&hash[..16])
            .join("WH3LuaSocketLate.dll")
    );
    assert_eq!(std::fs::read_to_string(&first).unwrap(), "dll-bytes");
    assert_eq!(
        prep::ensure_game_dll(&dir.join("appData"), &source, "luaSocket", "WH3LuaSocketLate.dll", "LuaSocket").unwrap(),
        first
    );
    let missing = dir.join("nope.dll");
    assert_eq!(
        prep::ensure_game_dll(&dir, &missing, "luaSocket", "WH3LuaSocketLate.dll", "LuaSocket").unwrap_err(),
        format!("LuaSocket DLL is missing: {}", missing.display())
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// The synthetic 10 field table of `test/optionPackGoldens.node.test.ts`.
fn synthetic_permissions_version() -> DbVersion {
    let field =
        |name: &str, kind: &str| json!({ "name": name, "field_type": kind, "is_key": false });
    DbVersion::from_json(
        &json!({ "version": 10, "fields": [
            field("faction", "StringU8"), field("general_unit", "Boolean"), field("unit", "StringU8"),
            field("siege_unit_attacker", "Boolean"), field("siege_unit_defender", "Boolean"),
            field("general_portrait", "OptionalStringU8"), field("general_uniform", "OptionalStringU8"),
            field("set_piece_character", "OptionalStringU8"), field("campaign_exclusive", "Boolean"),
            field("armory_item_set", "OptionalStringU8"),
        ] })
        .to_string(),
    )
    .unwrap()
}

fn synthetic_table(version: &DbVersion, rows: &[(&str, &str, bool)]) -> Vec<u8> {
    let rows: Vec<Vec<CellValue>> = rows
        .iter()
        .map(|(faction, unit, general)| {
            vec![
                CellValue::StringU8((*faction).into()),
                CellValue::Boolean(u8::from(*general)),
                CellValue::StringU8((*unit).into()),
                CellValue::Boolean(0),
                CellValue::Boolean(0),
                CellValue::OptionalStringU8(None),
                CellValue::OptionalStringU8(None),
                CellValue::OptionalStringU8(None),
                CellValue::Boolean(0),
                CellValue::OptionalStringU8(None),
            ]
        })
        .collect();
    let header = DbHeader {
        preamble: None,
        guid: None,
        version: Some(10),
        table_flag: 1,
    };
    db::encode_db_table(&header, version, &rows).unwrap()
}

fn tables(path: &str, file_name: &str, named: Vec<(&str, Vec<u8>)>) -> prep::PackPermissionTables {
    prep::PackPermissionTables {
        path: path.to_owned(),
        file_name: file_name.to_owned(),
        tables: named
            .into_iter()
            .map(|(name, bytes)| prep::PermissionTable {
                name: format!("{PERMISSIONS}{name}"),
                version: db::read_preamble(&bytes).unwrap().version,
                bytes,
            })
            .collect(),
    }
}

#[test]
fn the_units_as_generals_entry_reproduces_the_option_pack_golden() {
    // `test/optionPackGoldens.node.test.ts` "wh3-units-as-generals": a synthetic vanilla db.pack, one mod with three rows.
    let version = synthetic_permissions_version();
    let rows = [
        ("wh_main_emp_empire", "wh_main_emp_inf_swordsmen", false),
        ("wh_main_emp_empire", "wh_main_emp_cha_general", true),
        ("wh_main_brt_bretonnia", "wh_main_brt_cav_knights", true),
    ];
    let packs = vec![
        tables(
            "C:\\synthetic\\db.pack",
            "db.pack",
            vec![(
                "data__",
                synthetic_table(&version, &[("wh_main_emp_empire", "vanilla_unit", false)]),
            )],
        ),
        tables(
            "C:\\synthetic\\synthetic_mod.pack",
            "synthetic_mod.pack",
            vec![("mod_rows", synthetic_table(&version, &rows))],
        ),
    ];
    let entry = prep::units_as_generals_entry(
        &packs,
        &["C:\\synthetic\\synthetic_mod.pack".to_owned()],
        &|file_version| (file_version == Some(10)).then(|| version.clone()),
    )
    .expect("an entry");
    let out = dir_pack_bytes(vec![(
        "db\\units_custom_battle_permissions_tables\\!!!!whmm_out",
        entry,
    )]);
    let golden =
        std::fs::read(repo("test/fixtures/optionPack/wh3-units-as-generals.pack")).unwrap();
    assert_eq!(out.len(), golden.len());
    assert_eq!(sha256_hex(&out), sha256_hex(&golden));
}

#[test]
fn troy_launch_packs_use_its_frontend_loader_and_startup_movies() {
    let dir = temp_dir("troy-options");
    for campaign in [false, true] {
        let path = dir.join(if campaign { "campaign.pack" } else { "battle.pack" });
        let args = launch_packs::WriteOptionPackArgs {
            path_units: vec![],
            game: "troy".into(),
            flags: launch_packs::OptionPackFlags {
                skip_intro_movies: true,
                script_logging: true,
                auto_start_custom_battle: !campaign,
                auto_start_new_campaign: campaign,
                ..Default::default()
            },
            auto_start_scripts: Some(prep::auto_start_scripts("troy")),
            mixer_startpos_path: None,
            mimalloc_dll: None,
            lua_socket_loader: None,
            units_as_generals_base64: None,
        };
        launch_packs::write_pack(&path, PackGame::Troy, &args).unwrap();
        let reader = PackReader::open(&path.to_string_lossy(), PackGame::Troy, DEFAULT_MAX_INDEX_BYTES).unwrap();
        let entries = &reader.index().entries;
        let has = |name: &str| entries.iter().any(|entry| entry.name == name);
        assert_eq!(entries.len(), if campaign { 6 } else { 5 });
        for i in 1..=3 {
            assert!(has(&format!(r"movies\startup_movie_0{i}.ca_vp8")));
        }
        assert!(has(r"script\enable_console_logging"));
        assert_eq!(has(r"script\campaign\mod\pj_auto_new_campaign_continue.lua"), campaign);
        let name = if campaign { "pj_auto_new_campaign" } else { "pj_auto_custom_battles" };
        let index = entries.iter().position(|e| e.name == format!(r"script\mod_frontend\{name}.lua")).unwrap();
        let lua = reader.read_payload(index, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES).unwrap();
        assert!(lua.starts_with(format!("local campaign = {campaign}\n").as_bytes()));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// The option pack container around one entry, as the launch writes it.
fn dir_pack_bytes(entries: Vec<(&str, Vec<u8>)>) -> Vec<u8> {
    let dir = temp_dir("optpack");
    let path = dir.join("!!!!out.pack");
    let args = launch_packs::WriteOptionPackArgs {
        path_units: vec![],
        game: "wh3".into(),
        flags: Default::default(),
        auto_start_scripts: None,
        mixer_startpos_path: None,
        mimalloc_dll: None,
        lua_socket_loader: None,
        units_as_generals_base64: entries
            .first()
            .map(|(_, bytes)| crate::packs::base64(bytes)),
    };
    launch_packs::write_pack(&path, PackGame::Wh3, &args).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(dir);
    bytes
}

#[test]
fn units_as_generals_needs_a_vanilla_table_to_take_the_version_from() {
    let version = synthetic_permissions_version();
    let packs = vec![tables(
        "m",
        "m.pack",
        vec![("rows", synthetic_table(&version, &[("f", "u", false)]))],
    )];
    assert!(
        prep::units_as_generals_entry(&packs, &["m".to_owned()], &|_| Some(version.clone()))
            .is_none()
    );
}

// ---------------------------------------------------------------------------------------------------------------
// Through start_game

#[cfg(unix)]
mod game {
    use super::*;

    async fn run_flag_case(case_name: &str, option: &str) {
        let fixture = Fixture::new(case_name, true);
        let (result, _) = fixture
            .launch(
                fixture.request(vec![], json!({ option: true }), None),
                env_of(&fixture),
            )
            .await;
        assert!(result.started, "{case_name}: {result:?}");
        let golden = golden();
        let case = &golden["rendererLaunches"][case_name];
        let logs: Vec<String> = fixture
            .logs()
            .iter()
            .map(|line| fixture.normalise(line))
            .collect();
        assert_eq!(logs, golden_logs(case), "{case_name} logs");
        let (_, _, file, text) = fixture.recorded_launch();
        assert_eq!(file, "used_mods.txt");
        assert_eq!(
            normal(&fixture, &text),
            golden_text(case["fakeGame"]["mod_list"]["text"].as_str().unwrap()),
            "{case_name} mod list"
        );
        let pack = std::fs::read(user_file(&fixture, "tempPacks/!!!!out.pack")).unwrap();
        let (bytes, sha) = golden_user_file(case, "tempPacks/!!!!out.pack");
        assert_eq!(
            (pack.len() as u64, sha256_hex(&pack)),
            (bytes, sha),
            "{case_name} option pack bytes"
        );
        assert!(
            fixture.toasts().is_empty(),
            "{case_name}: {:?}",
            fixture.toasts()
        );
    }

    #[tokio::test]
    async fn each_option_flag_writes_the_golden_option_pack() {
        for (case, option) in [
            ("skip-intro", "isSkipIntroMoviesEnabled"),
            ("script-logging", "isScriptLoggingEnabled"),
            ("auto-battle", "isAutoStartCustomBattleEnabled"),
            ("auto-campaign", "isAutoStartNewCampaignEnabled"),
        ] {
            run_flag_case(case, option).await;
        }
    }

    #[tokio::test]
    async fn an_option_unsupported_by_the_game_writes_nothing() {
        let fixture = Fixture::new("unsupported", true);
        fixture
            .backend
            .shared
            .app
            .txn(|tx| tx.set("currentGame", "rome2".into()));
        let paths = Json::parse(
            &json!({ "rome2": { "gamePath": fixture.game.to_string_lossy(), "dataFolder": fixture.data.to_string_lossy() } })
                .to_string(),
        )
        .unwrap();
        fixture
            .backend
            .shared
            .app
            .txn(|tx| tx.set("gamesToGameFolderPaths", paths));
        std::fs::copy(
            fixture.game.join("Warhammer3.exe"),
            fixture.game.join("Rome2.exe"),
        )
        .unwrap();
        let (_, _) = fixture
            .launch(
                fixture.request(
                    vec![],
                    json!({ "isMakeUnitsGeneralsEnabled": true, "isScriptLoggingEnabled": true }),
                    None,
                ),
                env_of(&fixture),
            )
            .await;
        // Rome II supports no option: no option pack step ran at all.
        assert!(!user_file(&fixture, "tempPacks").exists());
        assert!(!fixture.logs().iter().any(|line| line == "making temp dir"));
    }

    #[tokio::test]
    async fn lua_socket_copies_the_dll_and_the_loader_goes_into_the_option_pack() {
        let fixture = Fixture::new("lua", true);
        let env = LaunchEnv {
            lua_socket_dll: Some(repo("tools/luaSocket/WH3LuaSocketLate.dll")),
            ..env_of(&fixture)
        };
        let (result, _) = fixture
            .launch(
                fixture.request(vec![], json!({ "isLuaSocketEnabled": true }), None),
                env,
            )
            .await;
        assert!(result.started, "{result:?}");
        let golden = golden();
        let case = &golden["rendererLaunches"]["lua-socket"];
        let logs: Vec<String> = fixture
            .logs()
            .iter()
            .map(|line| fixture.normalise(line))
            .collect();
        assert_eq!(logs, golden_logs(case));
        let (_, _, _, text) = fixture.recorded_launch();
        assert_eq!(
            normal(&fixture, &text),
            golden_text(case["fakeGame"]["mod_list"]["text"].as_str().unwrap())
        );
        // The DLL sits in a folder named by its hash, byte for byte. (The golden recorded an older DLL.)
        let shipped = std::fs::read(repo("tools/luaSocket/WH3LuaSocketLate.dll")).unwrap();
        let relative = format!(
            "luaSocket/{}/WH3LuaSocketLate.dll",
            &sha256_hex(&shipped)[..16]
        );
        assert_eq!(
            std::fs::read(user_file(&fixture, &relative)).unwrap(),
            shipped
        );
        let loader = pack_entry(
            &user_file(&fixture, "tempPacks/!!!!out.pack"),
            "script\\_lib\\mod\\whmm_luasocket_late_loader.lua",
        )
        .expect("the loader entry");
        let dll = user_file(&fixture, &relative);
        assert_eq!(
            String::from_utf8(loader).unwrap(),
            prep::lua_socket_loader_script(&dll.to_string_lossy(), LaunchPlatform::Direct)
        );
    }

    #[tokio::test]
    async fn mimalloc_copies_the_dll_and_a_missing_one_only_warns() {
        const MANIFEST: &str = "whmm_patches\\mimalloc.wh3patch.json";
        let options = json!({ "isGameOptimizationsEnabled": true, "enabledGameOptimizations": ["mimalloc"] });
        let shipped = repo("tools/mimalloc/WHMMMimalloc.dll");
        let hash = sha256_hex(&std::fs::read(&shipped).unwrap());
        let copied = format!("mimalloc/{}/WHMMMimalloc.dll", &hash[..16]);
        for present in [true, false] {
            let fixture = Fixture::new(if present { "mimalloc" } else { "mimalloc-missing" }, true);
            let missing = fixture.root.join("missing/WHMMMimalloc.dll");
            let env = LaunchEnv {
                mimalloc_dll: Some(if present { shipped.clone() } else { missing.clone() }),
                // The patches need the helper; without one the launch ends after the option pack was written.
                native_patch_helper: Some(fixture.root.join("missing/helper.exe")),
                ..env_of(&fixture)
            };
            fixture.launch(fixture.request(vec![], options.clone(), None), env).await;
            assert_eq!(user_file(&fixture, &copied).exists(), present);
            let pack = user_file(&fixture, "tempPacks/!!!!out.pack");
            assert_eq!(pack_entry(&pack, MANIFEST).is_some(), present);
            let small_blocks = "whmm_patches\\ai_small_blocks.wh3patch.json";
            assert_eq!(pack_entry(&pack, small_blocks).is_some(), !present, "the small blocks stay when it is left out");
        }
    }

    #[tokio::test]
    async fn a_missing_lua_socket_resource_stops_the_launch_like_the_golden() {
        let fixture = Fixture::new("lua-missing", true);
        let missing = fixture.root.join("tools/luaSocket/WH3LuaSocketLate.dll");
        let env = LaunchEnv {
            lua_socket_dll: Some(missing.clone()),
            ..env_of(&fixture)
        };
        let (result, outcome) = fixture
            .launch(
                fixture.request(vec![], json!({ "isLuaSocketEnabled": true }), None),
                env,
            )
            .await;
        let message = format!(
            "LuaSocket could not be prepared: LuaSocket DLL is missing: {}",
            missing.display()
        );
        assert_eq!(result, StartGameResult::failed(message.clone()));
        assert_eq!(outcome.message.as_deref(), Some(message.as_str()));
        let golden = golden();
        let case = &golden["rendererLaunches"]["lua-socket-missing-resource"];
        // Same shape as the golden: one log line, one warning toast, no game, no mod list line.
        let expected: Vec<String> = golden_logs(case)
            .iter()
            .map(|line| {
                line.replace(
                    &golden_text("<reference>\\source\\tools\\luaSocket\\WH3LuaSocketLate.dll"),
                    &fixture.normalise(&missing.to_string_lossy()),
                )
            })
            .collect();
        let logs: Vec<String> = fixture
            .logs()
            .iter()
            .map(|line| fixture.normalise(line))
            .collect();
        assert_eq!(logs, expected);
        assert_eq!(fixture.toasts(), vec![message]);
        assert!(!fixture.game.join("fake-game-record.json").exists());
        assert!(!fixture.game.join("used_mods.txt").exists());
    }

    #[tokio::test]
    async fn a_blocked_option_pack_directory_ends_the_launch_after_the_first_log_line() {
        let fixture = Fixture::new("temp-blocked", true);
        std::fs::write(user_file(&fixture, "tempPacks"), b"blocked").unwrap();
        let (result, outcome) = fixture
            .launch(
                fixture.request(vec![], json!({ "isSkipIntroMoviesEnabled": true }), None),
                env_of(&fixture),
            )
            .await;
        assert_eq!(result, StartGameResult::failed(STOPPED_MESSAGE));
        assert_eq!(outcome.message.as_deref(), Some(STOPPED_MESSAGE));
        let golden = golden();
        // The golden ends the same way (its staging cleanup line is T6a4's).
        let expected: Vec<String> =
            golden_logs(&golden["rendererLaunches"]["option-pack-directory-blocked"])
                .into_iter()
                .filter(|line| line == "making temp dir")
                .collect();
        assert_eq!(fixture.logs(), expected);
        assert!(fixture.toasts().is_empty());
        assert!(!fixture.game.join("used_mods.txt").exists());
    }

    #[tokio::test]
    async fn a_locked_option_pack_is_retried_with_one_toast_and_then_written() {
        if unsafe { libc::geteuid() } == 0 {
            return; // root opens read-only files for writing
        }
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new("locked", true);
        let pack = user_file(&fixture, "tempPacks/!!!!out.pack");
        std::fs::create_dir_all(pack.parent().unwrap()).unwrap();
        std::fs::write(&pack, b"old").unwrap();
        std::fs::set_permissions(&pack, std::fs::Permissions::from_mode(0o444)).unwrap();
        let terminated = Arc::new(AtomicUsize::new(0));
        let (unlock, counter) = (pack.clone(), terminated.clone());
        let env = LaunchEnv {
            // The game lets go after the first retry.
            checkpoint: Some(Arc::new(move |step| {
                if step == "option-pack-retry" {
                    std::fs::set_permissions(&unlock, std::fs::Permissions::from_mode(0o644))
                        .unwrap();
                }
            })),
            terminate_game: Some(Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            })),
            ..env_of(&fixture)
        };
        let (result, _) = fixture
            .launch(
                fixture.request(vec![], json!({ "isScriptLoggingEnabled": true }), None),
                env,
            )
            .await;
        assert!(result.started, "{result:?}");
        assert_eq!(fixture.toasts(), ["Game still closing, retrying..."]);
        assert_eq!(terminated.load(Ordering::SeqCst), 0);
        let written = std::fs::read(&pack).unwrap();
        assert_eq!(
            sha256_hex(&written),
            golden_user_file(
                &golden()["rendererLaunches"]["script-logging"],
                "tempPacks/!!!!out.pack"
            )
            .1
        );
        assert!(fixture
            .logs()
            .contains(&"done writing temp pack".to_owned()));
    }

    #[tokio::test]
    async fn an_option_pack_that_stays_locked_terminates_the_game_and_launches_without_it() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new("stuck", true);
        let pack = user_file(&fixture, "tempPacks/!!!!out.pack");
        std::fs::create_dir_all(pack.parent().unwrap()).unwrap();
        std::fs::write(&pack, b"old").unwrap();
        std::fs::set_permissions(&pack, std::fs::Permissions::from_mode(0o444)).unwrap();
        let terminated = Arc::new(AtomicUsize::new(0));
        let counter = terminated.clone();
        let env = LaunchEnv {
            terminate_game: Some(Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            })),
            ..env_of(&fixture)
        };
        let (result, _) = fixture
            .launch(
                fixture.request(vec![], json!({ "isScriptLoggingEnabled": true }), None),
                env,
            )
            .await;
        assert!(result.started);
        assert_eq!(
            terminated.load(Ordering::SeqCst),
            1,
            "terminated once, after the tenth attempt"
        );
        assert_eq!(fixture.toasts(), ["Game still closing, retrying..."]);
        assert!(fixture
            .logs()
            .contains(&"gave up trying to write temp pack".to_owned()));
        assert_eq!(std::fs::read(&pack).unwrap(), b"old");
        let (_, _, _, text) = fixture.recorded_launch();
        assert!(!text.contains("!!!!out.pack"), "{text}");
    }

    #[tokio::test]
    async fn a_failure_that_is_not_a_lock_is_reported_and_the_launch_goes_on() {
        let fixture = Fixture::new("write-error", true);
        // A directory where the pack should be: not a lock error, nothing is retried or terminated.
        std::fs::create_dir_all(user_file(&fixture, "tempPacks/!!!!out.pack")).unwrap();
        let terminated = Arc::new(AtomicUsize::new(0));
        let counter = terminated.clone();
        let env = LaunchEnv {
            terminate_game: Some(Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            })),
            ..env_of(&fixture)
        };
        let (result, _) = fixture
            .launch(
                fixture.request(vec![], json!({ "isScriptLoggingEnabled": true }), None),
                env,
            )
            .await;
        assert!(result.started);
        assert_eq!(terminated.load(Ordering::SeqCst), 0);
        let toasts = fixture.toasts();
        assert_eq!(toasts.len(), 1);
        assert!(
            toasts[0].starts_with("Could not write the launch option pack, starting without it: "),
            "{toasts:?}"
        );
        assert!(fixture.logs().contains(&toasts[0]));
        assert!(fixture
            .logs()
            .contains(&"gave up trying to write temp pack".to_owned()));
    }

    #[tokio::test]
    async fn units_as_generals_over_two_mods_and_the_vanilla_pack() {
        let fixture = Fixture::new("units", true);
        install_schema(&fixture);
        let schema = schema_wh3();
        let version = permissions_version(&schema);
        let workshop = fixture.root.join("workshop/900000001");
        write_pack(
            &workshop.join("a.pack"),
            vec![(
                &format!("{PERMISSIONS}a_rows"),
                permissions_table(&version, &[("fa", "ua1", false), ("fa", "ua2", true)]),
            )],
        );
        write_pack(
            &workshop.join("b.pack"),
            vec![
                (
                    &format!("{PERMISSIONS}b2"),
                    permissions_table(&version, &[("fb", "ub", true)]),
                ),
                (
                    &format!("{PERMISSIONS}b1"),
                    permissions_table(&version, &[("fb", "ub0", false)]),
                ),
            ],
        );
        vanilla_packs(
            &fixture,
            vec![(
                &format!("{PERMISSIONS}data__"),
                permissions_table(&version, &[("fv", "uv", false)]),
            )],
        );
        let mods = vec![
            mod_at("b.pack", &workshop, None),
            mod_at("a.pack", &workshop, None),
        ];
        let (result, _) = fixture
            .launch(
                fixture.request(mods, json!({ "isMakeUnitsGeneralsEnabled": true }), None),
                env_of(&fixture),
            )
            .await;
        assert!(result.started, "{result:?}");
        assert_eq!(fixture.toasts(), ["loc:processingMods"]);
        let golden = golden();
        let golden_case = &golden["rendererLaunches"]["units-as-generals"];
        let expected_logs: Vec<String> = golden_logs(golden_case);
        let logs: Vec<String> = fixture
            .logs()
            .iter()
            .map(|line| fixture.normalise(line))
            .collect();
        assert_eq!(logs, expected_logs, "the log order of the golden");
        keep(
            &user_file(&fixture, "tempPacks/!!!!out.pack"),
            "option-units-as-generals.pack",
        );
        let entry = pack_entry(
            &user_file(&fixture, "tempPacks/!!!!out.pack"),
            "db\\units_custom_battle_permissions_tables\\!!!!whmm_out",
        )
        .expect("the entry");
        let preamble = db::read_preamble(&entry).unwrap();
        assert_eq!(preamble.version, Some(11));
        assert_eq!(
            preamble.guid.map(|g| g.replace('\0', "")).as_deref(),
            Some("129d32d8-3563-4d4f-8e19-a815e834e456")
        );
        let rows = permissions_rows(&version, &entry);
        // Load order a, b, vanilla; by table name within a pack; every unit a general, the old generals also not.
        let expected = [
            ("ua1", true),
            ("ua2", true),
            ("ua2", false),
            ("ub0", true),
            ("ub", true),
            ("ub", false),
            ("uv", true),
        ];
        assert_eq!(
            rows,
            expected.map(|(unit, general)| (unit.to_owned(), general))
        );
        assert_eq!(
            preamble.row_count as usize,
            rows.len(),
            "the header counts the rows"
        );
    }

    #[tokio::test]
    async fn the_t6_permissions_fixture_gives_the_golden_rows() {
        // The golden's two-row table (`t6-permissions.tsv`) as the mod and as the vanilla db.pack: both promoted.
        let fixture = Fixture::new("units-golden", true);
        install_schema(&fixture);
        let schema = schema_wh3();
        let version = permissions_version(&schema);
        let table = permissions_table(
            &version,
            &[
                ("t6_fixture_faction", "t6_fixture_unit_a", false),
                ("t6_fixture_faction", "t6_fixture_unit_b", true),
            ],
        );
        let workshop = fixture.root.join("workshop/900000001");
        let name = format!("{PERMISSIONS}t6_permissions");
        write_pack(
            &workshop.join("t6-permissions.pack"),
            vec![(&name, table.clone())],
        );
        vanilla_packs(&fixture, vec![(&name, table)]);
        let mods = vec![mod_at("t6-permissions.pack", &workshop, None)];
        let (result, _) = fixture
            .launch(
                fixture.request(mods, json!({ "isMakeUnitsGeneralsEnabled": true }), None),
                env_of(&fixture),
            )
            .await;
        assert!(result.started, "{result:?}");
        let entry = pack_entry(
            &user_file(&fixture, "tempPacks/!!!!out.pack"),
            "db\\units_custom_battle_permissions_tables\\!!!!whmm_out",
        )
        .unwrap();
        let rows: Vec<(String, bool)> = permissions_rows(&version, &entry);
        let golden = golden();
        let expected: Vec<(String, bool)> = golden["rendererLaunches"]["units-as-generals"]
            ["verifiedOutputRows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["unit"].as_str().unwrap().to_owned(),
                    row["general_unit"].as_bool().unwrap(),
                )
            })
            .collect();
        assert_eq!(rows, expected);
        let (_, _, _, text) = fixture.recorded_launch();
        assert_eq!(
            normal(&fixture, &text),
            golden_text(
                golden["rendererLaunches"]["units-as-generals"]["fakeGame"]["mod_list"]["text"]
                    .as_str()
                    .unwrap()
            ),
        );
    }

    // -- Mixer ----------------------------------------------------------------------------------------------------

    fn mixer_world(fixture: &Fixture) {
        install_schema(fixture);
        let source = repo("test/launch-baseline/fixtures/mixer");
        for name in ["before.pack", "!b_mixer.pack", "after.pack", "db.pack"] {
            std::fs::copy(source.join(name), fixture.data.join(name)).unwrap();
        }
        write_pack(&fixture.data.join("data.pack"), vec![]);
        write_pack(&fixture.data.join("data_script.pack"), vec![]);
    }

    fn mixer_mods(fixture: &Fixture, before: &str) -> Vec<Value> {
        let mut mixer = mod_at("!b_mixer.pack", &fixture.data, Some(1));
        mixer["hasStartpos"] = json!(true);
        let mut first = mod_at(before, &fixture.data, Some(0));
        first["hasStartpos"] = json!(before != "before.pack");
        vec![first, mixer, mod_at("after.pack", &fixture.data, Some(2))]
            .into_iter()
            .map(|mut m| {
                m["isInData"] = json!(true);
                m
            })
            .collect()
    }

    #[tokio::test]
    async fn the_mixer_startpos_is_trimmed_cached_and_reused() {
        let fixture = Fixture::new("mixer", true);
        mixer_world(&fixture);
        let options = json!({ "isRemoveUnusedMixerFactionsEnabled": true });
        let (result, _) = fixture
            .launch(
                fixture.request(mixer_mods(&fixture, "before.pack"), options.clone(), None),
                env_of(&fixture),
            )
            .await;
        assert!(result.started, "{result:?}");
        let golden = golden();
        let case = &golden["rendererLaunches"]["mixer-trim"];
        let logs: Vec<String> = fixture
            .logs()
            .iter()
            .map(|line| fixture.normalise(line))
            .collect();
        assert_eq!(logs, golden_logs(case));
        assert_eq!(
            fixture.toasts(),
            ["Removing 2 unused Mixer factions (first time takes ~15 s)"]
        );
        let (_, _, _, text) = fixture.recorded_launch();
        assert_eq!(
            normal(&fixture, &text),
            golden_text(case["fakeGame"]["mod_list"]["text"].as_str().unwrap())
        );
        let pack = user_file(&fixture, "tempPacks/!!!!out.pack");
        keep(&pack, "option-mixer.pack");
        let (bytes, sha) = golden_user_file(case, "tempPacks/!!!!out.pack");
        let written = std::fs::read(&pack).unwrap();
        assert_eq!((written.len() as u64, sha256_hex(&written)), (bytes, sha));
        let startpos = pack_entry(&pack, "campaigns\\wh3_main_combi\\startpos.esf")
            .expect("the startpos entry");
        assert_eq!(
            sha256_hex(&startpos),
            case["verifiedStartpos"]["sha256"].as_str().unwrap(),
            "the trimmed startpos is the golden's"
        );
        let cache: Vec<PathBuf> = std::fs::read_dir(user_file(&fixture, "mixer-startpos"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(cache.len(), 1);
        let built_at = std::fs::metadata(&cache[0]).unwrap().modified().unwrap();

        // The repeat reuses the cache: no build toast, the same startpos, the cache file untouched.
        fixture.sink.main.lock().unwrap().clear();
        let _ = std::fs::remove_file(fixture.game.join("fake-game-record.json"));
        let (again, _) = fixture
            .launch(
                fixture.request(mixer_mods(&fixture, "before.pack"), options, None),
                env_of(&fixture),
            )
            .await;
        assert!(again.started);
        let repeat = &golden["rendererLaunches"]["mixer-trim-repeat"];
        let logs: Vec<String> = fixture
            .logs()
            .iter()
            .map(|line| fixture.normalise(line))
            .collect();
        assert_eq!(logs, golden_logs(repeat));
        assert!(fixture.toasts().is_empty());
        let startpos_again = pack_entry(&pack, "campaigns\\wh3_main_combi\\startpos.esf").unwrap();
        assert_eq!(startpos_again, startpos);
        assert_eq!(
            std::fs::metadata(&cache[0]).unwrap().modified().unwrap(),
            built_at
        );
    }

    #[tokio::test]
    async fn an_earlier_startpos_suppresses_the_trim_and_the_option_pack() {
        let fixture = Fixture::new("mixer-override", true);
        mixer_world(&fixture);
        let esf = std::fs::read(repo(
            "native/crates/whmm-esf/tests/fixtures/mini_startpos.esf",
        ))
        .unwrap();
        write_pack(
            &fixture.data.join("00-override.pack"),
            vec![("campaigns\\wh3_main_combi\\startpos.esf", esf)],
        );
        let (result, _) = fixture
            .launch(
                fixture.request(
                    mixer_mods(&fixture, "00-override.pack"),
                    json!({ "isRemoveUnusedMixerFactionsEnabled": true }),
                    None,
                ),
                env_of(&fixture),
            )
            .await;
        assert!(result.started, "{result:?}");
        let golden = golden();
        let case = &golden["rendererLaunches"]["mixer-override-before"];
        let logs: Vec<String> = fixture
            .logs()
            .iter()
            .map(|line| fixture.normalise(line))
            .collect();
        assert_eq!(logs, golden_logs(case));
        assert_eq!(
            fixture.toasts(),
            ["Not removing unused factions: 00-override.pack overrides Mixer's startpos"]
        );
        let (_, _, _, text) = fixture.recorded_launch();
        assert_eq!(
            normal(&fixture, &text),
            golden_text(case["fakeGame"]["mod_list"]["text"].as_str().unwrap())
        );
        assert!(!user_file(&fixture, "tempPacks/!!!!out.pack").exists());
    }

    #[tokio::test]
    async fn a_mixer_failure_warns_and_the_launch_goes_on_without_the_startpos() {
        let fixture = Fixture::new("mixer-fail", true);
        mixer_world(&fixture);
        // No schema folder: the trim fails.
        std::fs::remove_dir_all(fixture.root.join("userdata/schema")).unwrap();
        let (result, _) = fixture
            .launch(
                fixture.request(
                    mixer_mods(&fixture, "before.pack"),
                    json!({ "isRemoveUnusedMixerFactionsEnabled": true }),
                    None,
                ),
                env_of(&fixture),
            )
            .await;
        assert!(result.started);
        assert_eq!(
            fixture.toasts(),
            ["Couldn't trim Mixer startpos; launching with Mixer's original"]
        );
        assert!(fixture
            .logs()
            .contains(&"nothing to write in temp pack, leaving it out of the mod list".to_owned()));
    }

    // -- Data overwrites ------------------------------------------------------------------------------------------

    fn rule(table: &str, operation: &str, column: u32, value: &str) -> Value {
        json!({ "packFilePath": table, "columnsId": "c", "columnIndices": [column], "columnValues": [value], "operation": operation })
    }

    #[tokio::test]
    async fn a_valid_overwrite_replaces_the_mod_with_its_overwrite_pack() {
        let fixture = Fixture::new("overwrite", true);
        install_schema(&fixture);
        let schema = schema_wh3();
        let version = permissions_version(&schema);
        let workshop = fixture.root.join("workshop/900000001");
        let table = format!("{PERMISSIONS}t6_permissions");
        let source = workshop.join("t6-permissions.pack");
        write_pack(
            &source,
            vec![
                (
                    &table,
                    permissions_table(
                        &version,
                        &[
                            ("f", "t6_fixture_unit_a", false),
                            ("f", "t6_fixture_unit_b", true),
                        ],
                    ),
                ),
                ("script\\keep.lua", b"keep".to_vec()),
            ],
        );
        let mut edit = rule(&table, "EDIT", 2, "t6_fixture_unit_a");
        edit["overwriteIndex"] = json!(1);
        edit["overwriteData"] = json!(true);
        let mods = vec![mod_at("t6-permissions.pack", &workshop, None)];
        let options = json!({ "packDataOverwrites": { source.to_string_lossy(): [edit] } });
        let (result, _) = fixture
            .launch(fixture.request(mods, options, None), env_of(&fixture))
            .await;
        assert!(result.started, "{result:?}");
        let golden = golden();
        let case = &golden["rendererLaunches"]["overwrite-valid-table"];
        let logs: Vec<String> = fixture
            .logs()
            .iter()
            .map(|line| fixture.normalise(line))
            .collect();
        assert_eq!(logs, golden_logs(case));
        let (_, _, _, text) = fixture.recorded_launch();
        assert_eq!(
            normal(&fixture, &text),
            golden_text(case["fakeGame"]["mod_list"]["text"].as_str().unwrap())
        );
        let copy = fixture.game.join("whmm_overwrites/t6-permissions.pack");
        keep(&copy, "overwrite-t6-permissions.pack");
        let rows = permissions_rows(&version, &pack_entry(&copy, &table).unwrap());
        let expected: Vec<(String, bool)> = case["verifiedOutputRows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["unit"].as_str().unwrap().to_owned(),
                    row["general_unit"].as_bool().unwrap(),
                )
            })
            .collect();
        assert_eq!(rows, expected);
        assert_eq!(
            pack_entry(&copy, "script\\keep.lua").unwrap(),
            b"keep",
            "other entries are copied"
        );
        assert!(fixture.toasts().is_empty());
    }

    #[tokio::test]
    async fn a_refused_overwrite_stops_the_launch() {
        let fixture = Fixture::new("overwrite-refused", true);
        install_schema(&fixture);
        let version = permissions_version(&schema_wh3());
        let workshop = fixture.root.join("workshop/900000001");
        let table = format!("{PERMISSIONS}t6_permissions");
        let source = workshop.join("t6-permissions.pack");
        let rows = permissions_table(&version, &[("f", "t6_fixture_unit_a", false)]);
        write_pack(&source, vec![(&table, rows)]);
        // A folder where the overwrite pack goes: the write fails.
        std::fs::create_dir_all(fixture.game.join("whmm_overwrites/t6-permissions.pack")).unwrap();
        let mods = vec![mod_at("t6-permissions.pack", &workshop, None)];
        let options = json!({ "packDataOverwrites": {
            source.to_string_lossy(): [rule(&table, "REMOVE", 2, "t6_fixture_unit_a")] } });
        let (result, _) = fixture.launch(fixture.request(mods, options, None), env_of(&fixture)).await;
        assert!(!result.started, "{result:?}");
        let message = result.message.clone().unwrap_or_default();
        assert!(message.starts_with("Could not write the data overwrite pack for t6-permissions.pack"), "{message}");
    }

    fn two_tables_world(fixture: &Fixture, targets: Value) -> (PathBuf, Value) {
        let workshop = fixture.root.join("workshop/900000001");
        std::fs::create_dir_all(&workshop).unwrap();
        let source = workshop.join("t6-fixture.pack");
        std::fs::copy(
            repo("test/fixtures/overwritePack/pfh5-two-tables.pack"),
            &source,
        )
        .unwrap();
        let options = json!({ "packDataOverwrites": { source.to_string_lossy(): targets } });
        (workshop, options)
    }

    async fn skipped_overwrite_case(tag: &str, golden_case: &str, table: &str) {
        let fixture = Fixture::new(tag, true);
        install_schema(&fixture);
        let (workshop, options) =
            two_tables_world(&fixture, json!([rule(table, "REMOVE", 0, "o1")]));
        // A pack from an earlier launch must not shadow the original mod.
        std::fs::create_dir_all(fixture.game.join("whmm_overwrites")).unwrap();
        std::fs::write(
            fixture.game.join("whmm_overwrites/t6-fixture.pack"),
            b"stale",
        )
        .unwrap();
        let (result, _) = fixture
            .launch(
                fixture.request(
                    vec![mod_at("t6-fixture.pack", &workshop, None)],
                    options,
                    None,
                ),
                env_of(&fixture),
            )
            .await;
        assert!(result.started, "{result:?}");
        let golden = golden();
        let case = &golden["rendererLaunches"][golden_case];
        let golden_toast: Vec<String> = case["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["name"] == "addToast")
            .map(|event| event["payload"]["messages"][0].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(fixture.toasts(), golden_toast);
        let logs: Vec<String> = fixture
            .logs()
            .iter()
            .map(|line| fixture.normalise(line))
            .collect();
        let expected: Vec<String> = golden_logs(case)
            .into_iter()
            .filter(|line| !line.starts_with("Prepared "))
            .collect();
        assert_eq!(logs, expected);
        let (_, _, _, text) = fixture.recorded_launch();
        let want = golden_text(case["fakeGame"]["mod_list"]["text"].as_str().unwrap());
        // The golden loads the staged copy; here the mod loads from its Workshop folder.
        let want = want.replace(
            "add_working_directory \"<fixture>/game/whmm_copied_mods\";",
            "add_working_directory \"<fixture>/workshop/900000001\";",
        );
        assert_eq!(normal(&fixture, &text), want);
        assert!(
            !fixture
                .game
                .join("whmm_overwrites/t6-fixture.pack")
                .exists(),
            "the stale pack is removed"
        );
    }

    #[tokio::test]
    async fn an_overwrite_of_a_missing_table_is_skipped_and_the_original_loads() {
        skipped_overwrite_case(
            "overwrite-missing",
            "overwrite-target-missing",
            "db\\hdr_tables\\missing",
        )
        .await;
    }

    #[tokio::test]
    async fn an_overwrite_of_a_table_without_a_schema_is_skipped_and_the_original_loads() {
        skipped_overwrite_case(
            "overwrite-undecodable",
            "overwrite-undecodable-table",
            "db\\hdr_tables\\target",
        )
        .await;
    }

    #[tokio::test]
    async fn an_unreadable_overwrite_target_refuses_the_launch_and_creates_nothing() {
        let fixture = Fixture::new("overwrite-refused", true);
        install_schema(&fixture);
        let workshop = fixture.root.join("workshop/900000001");
        std::fs::create_dir_all(&workshop).unwrap();
        let source = workshop.join("garbage.pack");
        std::fs::write(&source, b"not a pack at all, only text").unwrap();
        let options = json!({ "packDataOverwrites": { source.to_string_lossy(): [rule("db\\hdr_tables\\target", "REMOVE", 0, "o1")] } });
        let (result, outcome) = fixture
            .launch(
                fixture.request(vec![mod_at("garbage.pack", &workshop, None)], options, None),
                env_of(&fixture),
            )
            .await;
        let golden = golden();
        let case = &golden["rendererLaunches"]["overwrite-unreadable-refused"];
        let expected = case["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["name"] == "addToast")
            .unwrap()["payload"]["messages"][0]
            .as_str()
            .unwrap()
            .replace(
                "<fixture>\\workshop\\900000001\\garbage.pack",
                &source.to_string_lossy(),
            );
        assert_eq!(result, StartGameResult::failed(expected.clone()));
        assert_eq!(outcome.message.as_deref(), Some(expected.as_str()));
        assert_eq!(fixture.toasts(), vec![expected.clone()]);
        assert!(fixture.logs().contains(&expected));
        assert!(
            !fixture.game.join("whmm_overwrites").exists(),
            "a refused launch leaves no overwrite folder"
        );
        assert!(!fixture.game.join("fake-game-record.json").exists());
    }

    // -- Modding-folder packs -------------------------------------------------------------------------------------

    #[tokio::test]
    async fn a_modding_folder_becomes_a_pack_in_the_mod_list() {
        let fixture = Fixture::new("modding", true);
        install_schema(&fixture);
        let folder = fixture.data.join("modding/LooseMod/script");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("main.lua"), "return 7\n").unwrap();
        let (result, _) = fixture
            .launch(fixture.request(vec![], json!({}), None), env_of(&fixture))
            .await;
        assert!(result.started, "{result:?}");
        let golden = golden();
        let case = &golden["rendererLaunches"]["modding-folder"];
        let logs: Vec<String> = fixture
            .logs()
            .iter()
            .map(|line| fixture.normalise(line))
            .collect();
        assert_eq!(logs, golden_logs(case));
        let (_, _, _, text) = fixture.recorded_launch();
        assert_eq!(
            normal(&fixture, &text),
            golden_text(case["fakeGame"]["mod_list"]["text"].as_str().unwrap())
        );
        keep(
            &fixture.game.join("whmm_modding/LooseMod.pack"),
            "modding-loose.pack",
        );
        let pack = std::fs::read(fixture.game.join("whmm_modding/LooseMod.pack")).unwrap();
        let game_files = case["artifacts"]["after"]["game"].as_array().unwrap();
        let expected = game_files
            .iter()
            .find(|file| file["path"] == "whmm_modding/LooseMod.pack")
            .unwrap();
        assert_eq!(pack.len() as u64, expected["bytes"].as_u64().unwrap());
        assert_eq!(sha256_hex(&pack), expected["sha256"].as_str().unwrap());
    }

    #[tokio::test]
    async fn a_modding_folder_named_like_an_enabled_mod_extends_it_and_replaces_it_in_the_list() {
        let fixture = Fixture::new("modding-append", true);
        install_schema(&fixture);
        let workshop = fixture.root.join("workshop/900000001");
        write_pack(
            &workshop.join("Target.pack"),
            vec![("script\\old.lua", b"old".to_vec())],
        );
        let folder = fixture.data.join("modding/Target/script");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("new.lua"), "new").unwrap();
        let source = workshop.join("Target.pack");
        let options = json!({ "userFlowOptions": { source.to_string_lossy(): { "flow": 1 } } });
        let (result, _) = fixture
            .launch(
                fixture.request(vec![mod_at("Target.pack", &workshop, None)], options, None),
                env_of(&fixture),
            )
            .await;
        assert!(result.started, "{result:?}");
        let generated = fixture.game.join("whmm_modding/Target.pack");
        assert_eq!(pack_entry(&generated, "script\\old.lua").unwrap(), b"old");
        assert_eq!(pack_entry(&generated, "script\\new.lua").unwrap(), b"new");
        let (_, _, _, text) = fixture.recorded_launch();
        let text = normal(&fixture, &text);
        assert_eq!(
            text,
            "add_working_directory \"<fixture>/game/whmm_modding\";\nmod \"Target.pack\";"
        );
    }

    #[tokio::test]
    async fn a_newer_pack_in_the_data_folder_blocks_the_modding_copy_like_the_golden() {
        let fixture = Fixture::new("modding-blocked", true);
        let modding = fixture.data.join("modding");
        std::fs::create_dir_all(&modding).unwrap();
        let source = modding.join("Blocked.pack");
        std::fs::write(&source, b"older").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&source)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        std::fs::write(fixture.data.join("Blocked.pack"), b"newer").unwrap();
        let mut blocked = mod_json("Blocked.pack", &modding, true, false);
        blocked["isInModding"] = json!(true);
        let (result, outcome) = fixture
            .launch(
                fixture.request(vec![blocked], json!({}), None),
                env_of(&fixture),
            )
            .await;
        assert_eq!(result, StartGameResult::failed(STOPPED_MESSAGE));
        assert_eq!(outcome.message.as_deref(), Some(STOPPED_MESSAGE));
        let golden = golden();
        let case = &golden["rendererLaunches"]["blocked-modding-folder"];
        let expected: Vec<String> = case["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["name"] == "addToast")
            .map(|event| event["payload"]["messages"][0].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(fixture.toasts(), expected);
        assert!(!fixture.game.join("used_mods.txt").exists());
        assert_eq!(
            std::fs::read(fixture.data.join("Blocked.pack")).unwrap(),
            b"newer"
        );
    }

    // -- Load order rules -----------------------------------------------------------------------------------------

    #[tokio::test]
    async fn the_launch_sorts_with_the_load_order_rules_in_the_state() {
        let fixture = Fixture::new("rules", true);
        let dir = fixture.data.clone();
        let mods = vec![
            mod_json("a.pack", &dir, true, true),
            mod_json("b.pack", &dir, true, true),
            mod_json("c.pack", &dir, true, true),
        ];
        super::super::write_missing_packs(&mods);
        fixture.backend.shared.app.txn(|tx| {
            tx.set(
                "allMods",
                Json::parse(&json!([{ "name": "a.pack" }, { "name": "b.pack" }, { "name": "c.pack" }]).to_string()).unwrap(),
            );
            tx.set(
                "loadOrderRules",
                Json::parse(&json!([{ "before": "c.pack", "after": "a.pack", "subjectPackName": "c.pack" }]).to_string()).unwrap(),
            );
        });
        let (result, _) = fixture
            .launch(fixture.request(mods, json!({}), None), env_of(&fixture))
            .await;
        assert!(result.started);
        let (_, _, _, text) = fixture.recorded_launch();
        assert_eq!(
            text,
            "\nmod \"c.pack\";\nmod \"a.pack\";\nmod \"b.pack\";".trim_start_matches('\n')
        );
    }
}

/// Replay of `test/fixtures/s22LaunchOptionPackStartposGolden.json` (`launchOptionPackStartpos.node.test.ts`): the
/// option pack with a Mixer startpos, an empty one and none.
#[test]
fn option_packs_with_a_mixer_startpos_are_the_golden_ones() {
    use whmm_core::json::Json;
    let golden = crate::golden_support::golden("s22LaunchOptionPackStartposGolden.json");
    // (id, skip intro movies, script logging, auto new campaign, startpos length)
    let cases: [(&str, bool, bool, bool, Option<u32>); 9] = [
        ("startpos-only", false, false, false, Some(4096)),
        ("startpos-tiny", false, false, false, Some(1)),
        ("startpos-large", false, false, false, Some(300_000)),
        ("empty-startpos-only", false, false, false, Some(0)),
        ("none-only", false, false, false, None),
        ("startpos-with-intro-and-logging", true, true, false, Some(4096)),
        ("empty-startpos-with-intro", true, false, false, Some(0)),
        ("none-with-intro", true, false, false, None),
        ("startpos-with-auto-new-campaign", false, false, true, Some(100)),
    ];
    assert_eq!(crate::golden_support::keys(&golden), cases.map(|case| case.0));
    let folder = std::env::temp_dir().join(format!("whmm-startpos-golden-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    for (id, skip_intro_movies, script_logging, auto_start_new_campaign, length) in cases {
        let startpos = length.map(|length| {
            let file = folder.join(format!("{id}.esf"));
            std::fs::write(&file, (0..length).map(|i| ((i * 31 + 7) & 255) as u8).collect::<Vec<u8>>()).unwrap();
            file.to_string_lossy().into_owned()
        });
        let args = launch_packs::WriteOptionPackArgs {
            path_units: Vec::new(),
            game: "wh3".into(),
            flags: launch_packs::OptionPackFlags { skip_intro_movies, script_logging, auto_start_custom_battle: false, auto_start_new_campaign, ..Default::default() },
            auto_start_scripts: auto_start_new_campaign.then(|| crate::app::launch::prep::auto_start_scripts("wh3")),
            mixer_startpos_path: startpos,
            mimalloc_dll: None,
            lua_socket_loader: None,
            units_as_generals_base64: None,
        };
        let target = folder.join(format!("{id}.pack"));
        let result = launch_packs::write_pack(&target, PackGame::Wh3, &args).unwrap();
        assert_eq!(result.notice, None, "{id}");
        let written = std::fs::read(&target).ok();
        assert_eq!(result.written, written.is_some(), "{id}");
        let record = crate::golden_support::object([
            ("written", Json::Bool(result.written)),
            ("size", written.as_ref().map_or(Json::Null, |bytes| Json::Num(bytes.len() as f64))),
            ("sha256", written.as_ref().map_or(Json::Null, |bytes| Json::Str(sha256_hex(bytes)))),
        ]);
        crate::golden_support::assert_equal(&record, golden.get(id).unwrap(), id);
    }
    let _ = std::fs::remove_dir_all(folder);
}

/// Every case of the two option pack manifests (`optionPackGoldens.node.test.ts`), written by the real writer from the
/// case's inputs, is the recorded file byte for byte (`optionPackReadBack` reads the same files).
#[test]
fn every_option_pack_manifest_case_is_written_byte_for_byte() {
    let folder = repo("test/fixtures/optionPack");
    let version = synthetic_permissions_version();
    let out = temp_dir("optpack-manifest");
    let mut seen = 0;
    for manifest in ["manifest.json", "manifest-games.json"] {
        let cases: serde_json::Value = serde_json::from_slice(&std::fs::read(folder.join(manifest)).unwrap()).unwrap();
        for case in cases.as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            let on = |name: &str| case["options"][name] == true;
            let rows: Vec<(&str, &str, bool)> = case["battlePermissionRows"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .map(|row| (row[0].as_str().unwrap(), row[1].as_str().unwrap(), row[2].as_bool().unwrap()))
                        .collect()
                })
                .unwrap_or_default();
            let units = on("isMakeUnitsGeneralsEnabled").then(|| {
                let packs = vec![
                    tables("C:\\synthetic\\db.pack", "db.pack", vec![("data__", synthetic_table(&version, &[("wh_main_emp_empire", "vanilla_unit", false)]))]),
                    tables("C:\\synthetic\\synthetic_mod.pack", "synthetic_mod.pack", vec![("mod_rows", synthetic_table(&version, &rows))]),
                ];
                let entry = prep::units_as_generals_entry(&packs, &["C:\\synthetic\\synthetic_mod.pack".to_owned()], &|file_version| {
                    (file_version == Some(10)).then(|| version.clone())
                })
                .expect("an entry");
                crate::packs::base64(&entry)
            });
            let startpos = case["mixerStartposHex"].as_str().map(|hex| {
                let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap()).collect();
                let path = out.join("startpos.esf");
                std::fs::write(&path, bytes).unwrap();
                path.to_string_lossy().into_owned()
            });
            let auto = on("isAutoStartCustomBattleEnabled") || on("isAutoStartNewCampaignEnabled");
            let args = launch_packs::WriteOptionPackArgs {
                path_units: Vec::new(),
                game: case["game"].as_str().unwrap().to_owned(),
                flags: launch_packs::OptionPackFlags {
                    skip_intro_movies: on("isSkipIntroMoviesEnabled"),
                    script_logging: on("isScriptLoggingEnabled"),
                    auto_start_custom_battle: on("isAutoStartCustomBattleEnabled"),
                    auto_start_new_campaign: on("isAutoStartNewCampaignEnabled"),
                    ..Default::default()
                },
                auto_start_scripts: auto.then(|| prep::auto_start_scripts(case["game"].as_str().unwrap())),
                mixer_startpos_path: startpos,
                mimalloc_dll: None,
                lua_socket_loader: case["luaSocketLoader"].as_str().map(str::to_owned),
                units_as_generals_base64: units,
            };
            let game = whmm_core::pack::PackGame::from_id(&args.game).unwrap();
            let path = out.join(format!("{id}.pack"));
            assert!(launch_packs::write_pack(&path, game, &args).unwrap().written, "{id}");
            let golden = std::fs::read(folder.join(case["file"].as_str().unwrap())).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), golden, "{id}");
            // The pack reader accepts it, older games without the compression byte included: the data fills the file.
            let file = std::fs::File::open(&path).unwrap();
            let size = golden.len() as u64;
            let mut signature = [0u8; 4];
            signature.copy_from_slice(&golden[..4]);
            let index = launch_packs::read_index(&file, size, &path, &signature).unwrap_or_else(|error| panic!("{id}: {error}"));
            let end = index.entries.iter().map(|entry| entry.start_pos + u64::from(entry.file_size)).max();
            assert_eq!(end, Some(size), "{id}");
            seen += 1;
        }
    }
    assert_eq!(seen, 13);
    std::fs::remove_dir_all(out).unwrap();
}
