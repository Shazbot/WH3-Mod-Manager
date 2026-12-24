//! The Electron behaviour the Tauri shell gets from Rust: staging info and cleanup, the config-read cleanup, the rules of
//! a saved pack, "Optimize now", the optimizer cache and report, the window title and the small viewer differences.
//! Temporary folders only; the process list is never read (`set_game_process_for_test`).
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use whmm_core::json::Json;

use super::state::test_support::{Recorder, temp_dir};
use crate::Backend;
use crate::workshop_optimizer::background::scheduler::{ContextArgs, UpdateArgs};
use crate::workshop_optimizer::optimizer::WorkshopOptimizerOpenArgs;

struct Fixture {
    backend: Backend,
    recorder: Arc<Recorder>,
    root: PathBuf,
    game: PathBuf,
    data: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let root = temp_dir(tag);
        let (game, data) = (root.join("game"), root.join("game").join("data"));
        std::fs::create_dir_all(&data).unwrap();
        let recorder = Arc::new(Recorder::default());
        let backend = Backend::new("test", recorder.clone());
        let state = &backend.shared.app;
        state.init_for_test(&root, false, false);
        state.launch.staging.set_game_process_for_test(false);
        let fixture = Self {
            backend,
            recorder,
            root,
            game,
            data,
        };
        fixture.folders(true);
        fixture.backend.shared.app.txn(|tx| {
            tx.inner.main_ready = true;
            tx.set("currentGame", "wh3".into());
            tx.set("currentLanguage", "en".into());
        });
        fixture
    }

    fn folders(&self, configured: bool) {
        let paths = if configured {
            json!({ "wh3": { "gamePath": self.game, "dataFolder": self.data } })
        } else {
            json!({ "wh3": {} })
        };
        let paths = Json::parse(&paths.to_string()).unwrap();
        self.backend.shared.app.txn(|tx| {
            tx.set("gamesToGameFolderPaths", paths);
        });
    }

    /// The staging folder with one 5 byte pack in it.
    fn staging(&self) -> PathBuf {
        let folder = self.game.join("whmm_copied_mods");
        std::fs::create_dir_all(folder.join("sub")).unwrap();
        std::fs::write(folder.join("sub").join("a.pack"), b"12345").unwrap();
        folder
    }

    /// A folder that is not ours, with a file that must survive.
    fn foreign(&self) -> PathBuf {
        let folder = self.root.join("foreign");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("keep.pack"), b"keep").unwrap();
        folder
    }

    fn sent(&self, channel: &str) -> Vec<Value> {
        self.recorder
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event.0 == "window:main" && event.1 == channel)
            .map(|event| serde_json::from_str(&event.2).unwrap())
            .collect()
    }

    fn pending(&self) -> Option<String> {
        self.backend.app().workshop_staging_cleanup_game_path()
    }

    fn owe_cleanup(&self) {
        self.backend
            .shared
            .app
            .launch
            .staging
            .set_cleanup_game_path(Some(self.game.to_string_lossy().into_owned()));
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// A directory link: a junction on Windows (no privilege needed), a symlink elsewhere.
fn link_folder(target: &Path, link: &Path) {
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap()
            .status
            .success()
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[tokio::test]
async fn staging_info_reports_the_size_and_fails_on_a_folder_that_is_not_ours() {
    let fixture = Fixture::new("staging-info");
    let app = fixture.backend.app();
    assert_eq!(
        app.workshop_staging_folder_info().await,
        json!({"success": true, "size": 0.0, "hasContents": false})
    );

    let staging = fixture.staging();
    link_folder(&fixture.foreign(), &staging.join("linked"));
    assert_eq!(
        app.workshop_staging_folder_info().await,
        json!({"success": true, "size": 5.0, "hasContents": true})
    );

    std::fs::remove_dir_all(&staging).unwrap();
    link_folder(&fixture.foreign(), &staging);
    let info = app.workshop_staging_folder_info().await;
    assert_eq!(
        (info["success"].clone(), info["size"].clone()),
        (json!(false), json!(0))
    );
    assert!(
        info["error"].as_str().unwrap().contains("non-directory"),
        "{info}"
    );

    fixture.folders(false);
    assert_eq!(
        app.workshop_staging_folder_info().await,
        json!({"success": true, "size": 0, "hasContents": false})
    );
}

#[tokio::test]
async fn clearing_removes_the_staging_folder_without_following_links() {
    let fixture = Fixture::new("staging-clear");
    let app = fixture.backend.app();
    fixture.owe_cleanup();
    let foreign = fixture.foreign();
    let staging = fixture.staging();
    link_folder(&foreign, &staging.join("linked"));

    assert_eq!(
        app.clear_workshop_staging_folder().await,
        json!({"success": true, "removed": true})
    );
    assert!(!staging.exists());
    assert!(foreign.join("keep.pack").is_file());
    assert_eq!(
        app.clear_workshop_staging_folder().await,
        json!({"success": true, "removed": false})
    );
    assert!(
        fixture.pending().is_some(),
        "a manual clear leaves the pending cleanup as it is"
    );
    assert!(fixture.sent("addToast").is_empty());
}

#[tokio::test]
async fn clearing_refuses_and_keeps_the_pending_cleanup() {
    let fixture = Fixture::new("staging-refuse");
    let app = fixture.backend.app();
    let host = &fixture.backend.shared.app.launch.staging;
    fixture.owe_cleanup();
    let staging = fixture.staging();

    host.set_game_process_for_test(true);
    let answer = app.clear_workshop_staging_folder().await;
    assert_eq!(answer["code"], "GAME_RUNNING", "{answer}");
    host.set_game_process_for_test(false);

    host.set_launch_staging_for_test();
    let answer = app.clear_workshop_staging_folder().await;
    assert_eq!(answer["code"], "CLEANUP_FAILED", "{answer}");
    host.clear_for_test();
    assert!(staging.join("sub").join("a.pack").is_file());

    std::fs::remove_dir_all(&staging).unwrap();
    let foreign = fixture.foreign();
    link_folder(&foreign, &staging);
    let answer = app.clear_workshop_staging_folder().await;
    assert_eq!(
        (answer["success"].clone(), answer["code"].clone()),
        (json!(false), json!("CLEANUP_FAILED"))
    );
    assert!(foreign.join("keep.pack").is_file());
    assert!(
        fixture.pending().is_some(),
        "a failed clear keeps the pending cleanup"
    );

    fixture.folders(false);
    assert_eq!(
        app.clear_workshop_staging_folder().await["code"],
        "CLEANUP_FAILED"
    );
    assert_eq!(fixture.sent("addToast").len(), 4);
    assert_eq!(fixture.sent("addToast")[0]["type"], "warning");
}

#[tokio::test]
async fn reading_the_config_cleans_a_stale_staging_folder_once() {
    let fixture = Fixture::new("staging-startup");
    let content = fixture.root.join("content");
    std::fs::create_dir_all(&content).unwrap();
    let config = |enabled: bool| {
        json!({
            "configVersion": 3, "currentGame": "wh3",
            "workshopModStagingMode": "symlink", "cleanUpWorkshopModStagingAfterGameExit": enabled,
            "gameFolderPaths": { "wh3": { "gamePath": fixture.game, "dataFolder": fixture.data, "contentFolder": content } },
            "games": {},
        })
        .to_string()
    };
    let app = fixture.backend.app();
    let staging = fixture.staging();

    std::fs::write(fixture.root.join("config.json"), config(false)).unwrap();
    app.read_config().await;
    assert!(staging.is_dir());

    std::fs::write(fixture.root.join("config.json"), config(true)).unwrap();
    fixture
        .backend
        .shared
        .app
        .launch
        .staging
        .set_launch_staging_for_test();
    app.read_config().await;
    assert!(staging.is_dir(), "never while a launch is staging");
    fixture.backend.shared.app.launch.staging.clear_for_test();

    app.read_config().await;
    assert!(!staging.exists());
    assert_eq!(fixture.pending(), None);
}

#[tokio::test]
async fn a_failed_startup_cleanup_is_reported_and_stays_pending() {
    let fixture = Fixture::new("staging-startup-failure");
    let staging = fixture.game.join("whmm_copied_mods");
    link_folder(&fixture.foreign(), &staging);
    let check = Some((true, Some(fixture.game.to_string_lossy().into_owned())));
    fixture
        .backend
        .shared
        .app
        .txn(|tx| tx.inner.staging_cleanup_check = check);
    fixture
        .backend
        .app()
        .check_staging_cleanup_after_config_read()
        .await;
    assert!(fixture.root.join("foreign").join("keep.pack").is_file());
    assert!(fixture.pending().is_some());
    assert_eq!(fixture.sent("addToast").len(), 1);
}

/// A PFH5 pack with one stored entry.
fn write_pack(path: &Path, entry: &str, payload: &[u8]) {
    let name = format!("{entry}\0");
    let mut bytes = b"PFH5".to_vec();
    for value in [3u32, 0, 0, 1, 4 + 1 + name.len() as u32, 0x7fff_ffff] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes.extend_from_slice(&(payload.len() as i32).to_le_bytes());
    bytes.push(0);
    bytes.extend_from_slice(name.as_bytes());
    bytes.extend_from_slice(payload);
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn a_saved_rules_file_replaces_the_rules_of_its_pack() {
    let fixture = Fixture::new("saved-rules");
    let app = fixture.backend.app();
    let pack = fixture.data.join("mine.pack");
    let path = pack.to_string_lossy().into_owned();
    let other = json!([{"before": "a.pack", "after": "b.pack"}]);
    let start = Json::parse(&json!({ "other.pack": other }).to_string()).unwrap();
    fixture.backend.shared.app.set_mod_load_order_rules(start);
    let rules = || fixture.sent("setModLoadOrderRules");

    write_pack(&pack, "whmm\\load_order.whmm", b"BEFORE\tz.pack\n");
    app.update_saved_pack_load_order_rules(
        &path,
        r#"{"upserts":[{"name":"db\\x"}],"deleted":[]}"#,
        Some("mine"),
    );
    assert!(rules().is_empty(), "no rules file was saved");

    app.update_saved_pack_load_order_rules(
        &path,
        r#"{"upserts":[{"name":"whmm/load_order.whmm"}],"deleted":[]}"#,
        Some("mine"),
    );
    let sent = rules().pop().unwrap();
    assert_eq!(sent["mine"][0]["after"], "z.pack", "{sent}");
    assert_eq!(sent["other.pack"], other);

    write_pack(&pack, "db\\x", b"x");
    app.update_saved_pack_load_order_rules(
        &path,
        r#"{"upserts":[],"deleted":["whmm\\load_order.whmm"]}"#,
        Some("mine"),
    );
    assert_eq!(rules().pop().unwrap(), json!({ "other.pack": other }));
}

#[tokio::test]
async fn a_cancelled_or_taken_over_optimizer_run() {
    let fixture = Fixture::new("optimize-now-state");
    let app = fixture.backend.app();
    let host = &fixture.backend.shared.app.launch.staging;

    host.set_launch_staging_for_test();
    assert_eq!(app.optimize_workshop_now("tauri-main").await, "notStarted");
    assert!(fixture.sent("workshopModStagingProgress").is_empty());
    assert!(
        host.refuses_launch_for_test(true),
        "a launch run is never taken over"
    );

    let run = host.set_optimizer_run_for_test("tauri-main");
    assert_eq!(
        app.optimize_workshop_now("tauri-main").await,
        "notStarted",
        "no second run"
    );
    assert!(host.refuses_launch_for_test(false));
    assert!(!host.refuses_launch_for_test(true));
    drop(run);

    host.set_optimizer_run_for_test("tauri-main");
    app.cancel_workshop_staging(r#"{"senderId":"tauri-main"}"#);
    let sent = fixture.sent("workshopModStagingProgress");
    assert_eq!(sent.last().unwrap()["status"], "canceling");
    app.skip_workshop_optimization(r#"{"senderId":"tauri-main"}"#);
    assert_eq!(fixture.sent("workshopModStagingProgress").len(), sent.len());
}

#[tokio::test]
async fn optimize_now_shows_progress_and_says_when_nothing_is_to_do() {
    let fixture = Fixture::new("optimize-now");
    let app = fixture.backend.app();
    let options = ContextArgs {
        open_args: WorkshopOptimizerOpenArgs {
            handle_id: String::new(),
            game_folder_units: Vec::new(),
            cache_root_units: None,
            data_folder_units: Vec::new(),
            host_exe_units: Vec::new(),
            schema_path_units: None,
            user_data_units: Vec::new(),
            game: "wh3".into(),
            vanilla_pack_names: Vec::new(),
            wvfc_generation: 0,
            options: Default::default(),
            compress_rigid_models: false,
            low_priority: true,
            parent_pid: None,
            load_order: Vec::new(),
        },
        data_pack_names: Vec::new(),
    };
    app.workshop_optimizer_background_context(options)
        .await
        .unwrap();
    app.workshop_optimizer_background_update(UpdateArgs { mods: None })
        .await
        .unwrap();

    let outcome = app.optimize_workshop_now("tauri-main").await;
    let sent = fixture.sent("workshopModStagingProgress");
    assert_eq!(sent.first().unwrap()["stage"], "preparing");
    assert_eq!(sent.last().unwrap()["status"], "complete");
    assert!(!app.workshop_staging_is_active());
    let toasts = fixture.sent("addToast");
    assert_eq!(
        toasts.len(),
        usize::from(outcome == "nothingToDo"),
        "{outcome}: {toasts:?}"
    );
    assert_eq!(outcome, "nothingToDo");
}

#[tokio::test]
async fn optimizer_cache_messages_codes_and_report() {
    let fixture = Fixture::new("optimizer-cache");
    let app = fixture.backend.app();
    assert_eq!(app.optimizer_cache_info().await["success"], true);

    fixture.backend.shared.app.set_game_running(true);
    let busy = app.clear_optimizer_cache(false).await;
    assert_eq!(busy["code"], "STAGING_ACTIVE");
    assert_ne!(busy["error"], "workshopOptimizerCacheBusy", "translated");
    fixture.backend.shared.app.set_game_running(false);
    assert_eq!(
        app.clear_optimizer_cache(false).await,
        json!({"success": true})
    );

    let cache = fixture.game.join("whmm_optimized_mods");
    let _ = std::fs::remove_dir_all(&cache);
    link_folder(&fixture.foreign(), &cache);
    let failed = app.clear_optimizer_cache(false).await;
    // A junction is refused; a Unix symlink is removed as a link. Neither is followed.
    #[cfg(windows)]
    assert_eq!(failed["code"], "CLEAR_FAILED", "{failed}");
    #[cfg(unix)]
    let _ = failed;
    assert!(fixture.root.join("foreign").join("keep.pack").is_file());

    assert!(app.optimizer_report_path("missing.pack").is_err());
    assert_eq!(fixture.sent("addToast").pop().unwrap()["type"], "info");

    fixture.folders(false);
    assert_eq!(
        app.optimizer_cache_info().await,
        json!({"success": true, "size": 0, "hasContents": false})
    );
}

#[test]
fn the_window_title_counts_the_enabled_and_hidden_mods() {
    let fixture = Fixture::new("title");
    let mods = Json::parse(r#"[{"name":"a.pack"},{"name":"b.pack"}]"#).unwrap();
    fixture
        .backend
        .shared
        .app
        .set_enabled_mods(mods.as_arr().unwrap().to_vec());
    let app = fixture.backend.app();
    assert_eq!(
        app.main_window_title(r#"{"config":{"hiddenModNames":["b.pack"]}}"#, "3.0.0"),
        "WH3 Mod Manager v3.0.0: 2 mods enabled (1 of those hidden) for Warhammer 3"
    );
    assert_eq!(
        app.main_window_title("{}", "3.0.0"),
        "WH3 Mod Manager v3.0.0: 2 mods enabled for Warhammer 3"
    );
}

#[tokio::test]
async fn trees_without_a_data_folder_answer_nothing() {
    let fixture = Fixture::new("no-data-folder");
    fixture.folders(false);
    let app = fixture.backend.app();
    assert_eq!(app.tech_tree_text("set", None).await.unwrap(), None);
    assert_eq!(app.tech_catalog_text(None).await.unwrap(), None);
}

#[tokio::test]
async fn disk_import_and_export_answer_like_electron() {
    let fixture = Fixture::new("viewer-import");
    let app = fixture.backend.app();
    let pack = fixture.data.join("mine.pack");
    write_pack(&pack, "text\\a.txt", b"hello");
    let path = pack.to_string_lossy().into_owned();

    let out = fixture.root.join("out");
    let exported = app
        .viewer_export_files_text(
            path.clone(),
            out.to_string_lossy().into_owned(),
            r#"["text\\a.txt","text\\none.txt"]"#,
            "",
        )
        .await
        .unwrap();
    let exported: Value = serde_json::from_str(&exported).unwrap();
    assert_eq!(
        (
            exported["success"].clone(),
            exported["writtenCount"].clone()
        ),
        (json!(true), json!(1)),
        "{exported}"
    );
    assert_eq!(
        exported["skipped"],
        json!([{"name": "text\\none.txt", "reason": "File was not found in the pack"}])
    );
    assert_eq!(
        std::fs::read(out.join("text").join("a.txt")).unwrap(),
        b"hello"
    );

    std::fs::remove_dir_all(&out).unwrap();
    std::fs::create_dir_all(out.join("text").join("a.txt")).unwrap();
    let failed = app
        .viewer_export_files_text(
            path.clone(),
            out.to_string_lossy().into_owned(),
            r#""all""#,
            "",
        )
        .await
        .unwrap();
    let failed: Value = serde_json::from_str(&failed).unwrap();
    assert_eq!(failed["success"], false, "{failed}");
    assert!(
        failed["error"]
            .as_str()
            .unwrap()
            .starts_with("text\\a.txt: "),
        "{failed}"
    );

    let source = fixture.root.join("a.txt");
    std::fs::write(&source, b"new").unwrap();
    let sources = json!([{"path": source, "kind": "file"}]).to_string();
    let plan = async || {
        app.viewer_import_plan_for_pack(path.clone(), &sources, "text", "[]")
            .await
            .unwrap()
    };
    let taken: Value = serde_json::from_str(&plan().await).unwrap();
    assert_eq!(taken["items"][0]["conflictsWith"], "pack", "{taken}");
    let stage = json!({"path": path, "game": "wh3", "operations": [{"kind": "delete", "name": "text\\a.txt"}]});
    fixture
        .backend
        .call("pack_stage", &stage.to_string(), None)
        .await
        .unwrap();
    let free: Value = serde_json::from_str(&plan().await).unwrap();
    assert!(free["items"][0]["conflictsWith"].is_null(), "{free}");
}

/// `exportPaths`: a packed name that would leave the chosen folder is skipped, never written.
#[tokio::test]
async fn export_skips_a_name_that_leaves_the_output_folder() {
    let fixture = Fixture::new("viewer-export-traversal");
    let app = fixture.backend.app();
    let pack = fixture.data.join("mine.pack");
    write_pack(&pack, "db_like\\..\\..\\outside.txt", b"escape");
    let out = fixture.root.join("deep").join("out");
    let exported = app
        .viewer_export_files_text(pack.to_string_lossy().into_owned(), out.to_string_lossy().into_owned(), r#""all""#, "")
        .await
        .unwrap();
    let exported: Value = serde_json::from_str(&exported).unwrap();
    assert_eq!((&exported["writtenCount"], &exported["skipped"][0]["reason"]), (&json!(0), &json!("Invalid output path")), "{exported}");
    assert!(!fixture.root.join("outside.txt").exists() && !fixture.root.join("deep").join("outside.txt").exists());
}

/// Parsed tables are exported as TSV, staged values win over the file, and what cannot be exported is named.
#[tokio::test]
async fn export_writes_tables_as_tsv_with_staged_files_taking_precedence() {
    let fixture = Fixture::new("viewer-export-tables");
    let app = fixture.backend.app();
    let schema = fixture.root.join("schema.json.zst");
    let definitions = json!({"definitions": {"export_tables": [{"version": 0, "fields": [
        {"name": "key", "field_type": "StringU8", "is_key": true},
        {"name": "optional", "field_type": "OptionalStringU8", "is_key": false},
        {"name": "value", "field_type": "F32", "is_key": false}]}]}});
    std::fs::write(&schema, whmm_core::zstd_codec::compress(definitions.to_string().as_bytes(), 1).unwrap()).unwrap();
    // One row: "row_0", a present empty optional string, 0.25.
    let mut table = vec![1u8, 1, 0, 0, 0, 5, 0];
    table.extend_from_slice(b"row_0");
    table.extend_from_slice(&[1, 0, 0]);
    table.extend_from_slice(&0.25f32.to_le_bytes());
    let pack = fixture.data.join("mine.pack");
    let entries: Vec<_> = [
        ("db\\export_tables\\data", table),
        ("db\\export_tables\\broken", b"not a table".to_vec()),
        ("script\\disk.bin", vec![0, 255, 1, 2]),
    ]
    .into_iter()
    .map(|(name, buffer)| whmm_core::pack_write::PackWriteEntry::buffer(name, buffer, false))
    .collect();
    let metadata = whmm_core::pack_write::PackWriteMetadata {
        game: whmm_core::pack::PackGame::Wh3, byte_mask: 3, ref_file_count: 0, header_buffer: [255, 255, 255, 127],
        dependencies: Vec::new(), dependency_bytes: None, trailing_bytes: None, pack_type: None,
    };
    whmm_core::pack_write::write_raw_pack(&pack.to_string_lossy(), &entries, &metadata).unwrap();
    let path = pack.to_string_lossy().into_owned();
    let stage = json!({"path": path, "game": "wh3", "operations": [{"kind": "upsertText", "name": "script\\staged.lua", "text": "staged payload"}]});
    fixture.backend.call("pack_stage", &stage.to_string(), None).await.unwrap();

    let out = fixture.root.join("out");
    let selected = json!(["db\\export_tables\\data", "db\\export_tables\\broken", "script\\disk.bin", "script\\staged.lua"]);
    let exported = app
        .viewer_export_files_text(path, out.to_string_lossy().into_owned(), &selected.to_string(), &schema.to_string_lossy())
        .await
        .unwrap();
    let exported: Value = serde_json::from_str(&exported).unwrap();
    assert_eq!((&exported["success"], &exported["writtenCount"]), (&json!(true), &json!(3)), "{exported}");
    assert_eq!(exported["skipped"], json!([{"name": "db\\export_tables\\broken", "reason": "No matching parsed table schema"}]));
    let tsv = std::fs::read_to_string(out.join("db").join("export_tables").join("data.tsv")).unwrap();
    assert!(tsv.ends_with("row_0\t\t0.250"), "{tsv}");
    assert_eq!(std::fs::read(out.join("script").join("disk.bin")).unwrap(), [0, 255, 1, 2]);
    assert_eq!(std::fs::read(out.join("script").join("staged.lua")).unwrap(), b"staged payload");
}
