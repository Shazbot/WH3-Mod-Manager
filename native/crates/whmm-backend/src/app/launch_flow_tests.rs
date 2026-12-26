// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Tests of the T6a3 launch flows (`launch_flows.rs`) and native patch section (`launch_native.rs`) through
//! `start_game` against the T6-0 fake game and the fake native patch helper, with the recorded Electron baseline
//! (`test/launch-baseline/windows-electron-4248e2e1.json`) as the golden. Disposable fixtures only: nothing here starts
//! the real game, Steam or the real helper. Unix only (the fake game is started through a wrapper script), and the
//! tests need the examples: `cargo build -p whmm-backend --example fake_game --example fake_native_patch_helper`.
use super::prep_tests::{
    install_schema, keep, normal, pack_entry, permissions_rows, permissions_table,
    permissions_version, schema_wh3, vanilla_packs, write_pack, PERMISSIONS,
};
use super::*;

const MANIFEST_TXT: &str = "data.pack\ndata_script.pack\ndb.pack\n";

fn flow_input() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../test/launch-baseline/flow-live-xml-input.json");
    serde_json::from_slice(&std::fs::read(path).expect("the flow fixture")).unwrap()
}

/// The vanilla packs and `manifest.txt` a flow launch needs (without the manifest the cache has no key), the schema,
/// and `flow-overwrite.pack` in the data folder: the permissions table, the launch flow and its XML.
fn flow_world(fixture: &Fixture) -> PathBuf {
    install_schema(fixture);
    vanilla_packs(fixture, vec![]);
    std::fs::write(fixture.data.join("manifest.txt"), MANIFEST_TXT).unwrap();
    let input = flow_input();
    let files = input["files"].as_array().unwrap();
    let text = |index: usize| files[index]["text"].as_str().unwrap().as_bytes().to_vec();
    let version = permissions_version(&schema_wh3());
    let path = fixture.data.join("flow-overwrite.pack");
    write_pack(
        &path,
        vec![
            (
                &format!("{PERMISSIONS}t6_permissions"),
                permissions_table(
                    &version,
                    &[
                        ("f", "t6_fixture_unit_a", false),
                        ("f", "t6_fixture_unit_b", true),
                    ],
                ),
            ),
            ("whmmflows\\launch_xml.json", text(0)),
            ("UI\\Layout\\shared.xml", text(1)),
        ],
    );
    path
}

fn flow_mods(fixture: &Fixture) -> Vec<Value> {
    vec![mod_json("flow-overwrite.pack", &fixture.data, true, true)]
}

fn case_logs(case: &Value, fixture: &Fixture) -> (Vec<String>, Vec<String>) {
    let golden: Vec<String> = golden_logs(case);
    let logs = fixture
        .logs()
        .iter()
        .map(|line| fixture.normalise(line))
        .collect();
    (logs, golden)
}

fn mod_list_text(fixture: &Fixture) -> String {
    let (_, _, _, text) = fixture.recorded_launch();
    normal(fixture, &text)
}

fn golden_mod_list(case: &Value) -> String {
    super::prep_tests::golden_text(case["fakeGame"]["mod_list"]["text"].as_str().unwrap())
}

#[tokio::test]
async fn the_first_flow_launch_runs_the_flow_and_stores_the_cache_and_the_second_reuses_it() {
    let fixture = Fixture::new("flow-cache", true);
    flow_world(&fixture);
    let golden = golden();
    let (result, _) = fixture
        .launch(
            fixture.request(flow_mods(&fixture), json!({}), None),
            super::prep_tests::env_of(&fixture),
        )
        .await;
    assert!(result.started, "{result:?} {:?}", fixture.logs());
    let store = &golden["rendererLaunches"]["flow-cache-store"];
    let (logs, golden_lines) = case_logs(store, &fixture);
    assert_eq!(logs, golden_lines);
    assert_eq!(fixture.toasts(), ["Processing flows..."]);
    assert_eq!(mod_list_text(&fixture), golden_mod_list(store));
    let pack = fixture.game.join("whmm_flows/xml_targets_shared.pack");
    assert!(pack.is_file());
    keep(&pack, "flow-xml-targets-shared.pack");
    let xml = pack_entry(&pack, "UI/Layout/shared.xml")
        .or_else(|| pack_entry(&pack, "UI\\Layout\\shared.xml"))
        .expect("the edited XML");
    assert!(String::from_utf8_lossy(&xml).contains(r#"<item id="t" n="v" />"#));
    let cache = fixture.root.join("userdata/flow-execution-cache.bin");
    let stored = std::fs::read(&cache).expect("the stored cache");
    let pack_bytes = std::fs::read(&pack).unwrap();

    // The same launch again: the cache hit, the same flow pack, the cache file untouched.
    let _ = std::fs::remove_file(fixture.game.join("fake-game-record.json"));
    fixture.sink.main.lock().unwrap().clear();
    let (result, _) = fixture
        .launch(
            fixture.request(flow_mods(&fixture), json!({}), None),
            super::prep_tests::env_of(&fixture),
        )
        .await;
    assert!(result.started);
    let hit = &golden["rendererLaunches"]["flow-cache-hit"];
    let (logs, golden_lines) = case_logs(hit, &fixture);
    assert_eq!(logs, golden_lines);
    assert_eq!(fixture.toasts(), ["Using cached flow output..."]);
    assert_eq!(mod_list_text(&fixture), golden_mod_list(hit));
    assert_eq!(std::fs::read(&cache).unwrap(), stored);
    assert_eq!(std::fs::read(&pack).unwrap(), pack_bytes);
}

#[tokio::test]
async fn a_flow_reads_the_overwrite_copy_and_the_overwrite_pack_loads_before_the_flow_pack() {
    let fixture = Fixture::new("flow-overwrite", true);
    let source = flow_world(&fixture);
    let table = format!("{PERMISSIONS}t6_permissions");
    let mut edit = json!({ "packFilePath": table, "columnsId": "c", "columnIndices": [2], "columnValues": ["t6_fixture_unit_a"], "operation": "EDIT" });
    edit["overwriteIndex"] = json!(1);
    edit["overwriteData"] = json!(true);
    let options = json!({ "packDataOverwrites": { source.to_string_lossy(): [edit] } });
    let (result, _) = fixture
        .launch(
            fixture.request(flow_mods(&fixture), options, None),
            super::prep_tests::env_of(&fixture),
        )
        .await;
    assert!(result.started, "{result:?} {:?}", fixture.logs());
    let golden = golden();
    let case = &golden["rendererLaunches"]["flow-after-overwrite"];
    let (logs, golden_lines) = case_logs(case, &fixture);
    assert_eq!(logs, golden_lines);
    assert_eq!(fixture.toasts(), ["Processing flows..."]);
    assert_eq!(mod_list_text(&fixture), golden_mod_list(case));
    let copy = fixture.game.join("whmm_overwrites/flow-overwrite.pack");
    let rows = permissions_rows(
        &permissions_version(&schema_wh3()),
        &pack_entry(&copy, &format!("{PERMISSIONS}t6_permissions")).unwrap(),
    );
    assert_eq!(
        rows,
        [
            ("t6_fixture_unit_a".to_owned(), true),
            ("t6_fixture_unit_b".to_owned(), true)
        ]
    );
    let flow_pack = fixture.game.join("whmm_flows/xml_targets_shared.pack");
    keep(&flow_pack, "flow-after-overwrite-output.pack");
    keep(&copy, "flow-after-overwrite-overwrite.pack");
    assert!(flow_pack.is_file());
}

#[tokio::test]
async fn a_blocked_flow_output_directory_is_a_launch_error_before_the_game() {
    let fixture = Fixture::new("flow-blocked", true);
    flow_world(&fixture);
    std::fs::write(fixture.game.join("whmm_flows"), b"not a directory").unwrap();
    let (result, outcome) = fixture
        .launch(
            fixture.request(flow_mods(&fixture), json!({}), None),
            super::prep_tests::env_of(&fixture),
        )
        .await;
    let message = result.message.clone().expect("a message");
    assert!(
        message.starts_with(&format!(
            "Could not clear flow output directory '{}':",
            fixture.game.join("whmm_flows").display()
        )),
        "{message}"
    );
    assert!(!result.started);
    assert_eq!(outcome.message.as_deref(), Some(message.as_str()));
    assert_eq!(fixture.logs(), std::slice::from_ref(&message));
    assert_eq!(fixture.toasts(), [message]);
    assert!(!fixture.game.join("fake-game-record.json").exists());
    // The golden: the same two lines, with the Windows error text.
    let golden = golden();
    let case = &golden["rendererLaunches"]["flow-output-directory-blocked"];
    assert_eq!(golden_logs(case).len(), 1);
    assert!(case["fakeGame"].is_null());
}

#[tokio::test]
async fn a_game_that_changed_while_the_flows_prepared_stops_the_launch() {
    let fixture = Fixture::new("flow-game-change", true);
    flow_world(&fixture);
    let backend = fixture.backend.clone();
    let mut env = super::prep_tests::env_of(&fixture);
    env.checkpoint = Some(Arc::new(move |step| {
        if step == "captured" {
            backend
                .shared
                .app
                .txn(|tx| tx.set("currentGame", "wh2".into()));
        }
    }));
    let (result, _) = fixture
        .launch(fixture.request(flow_mods(&fixture), json!({}), None), env)
        .await;
    // The game changed before the flows ran: nothing was written for them and nothing started.
    assert_eq!(
        result,
        StartGameResult::failed("The game changed while preparing launch flows.")
    );
    assert_eq!(
        fixture.toasts(),
        ["The game changed while preparing launch flows."]
    );
    assert!(!fixture.game.join("whmm_flows").exists());
    assert!(!fixture.game.join("fake-game-record.json").exists());
}

// ---------------------------------------------------------------------------------------------------------------
// Native patches

fn fake_helper_binary() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let found = exe
        .ancestors()
        .map(|dir| dir.join("examples").join("fake_native_patch_helper"))
        .find(|path| path.is_file());
    found.unwrap_or_else(|| panic!("build the fake helper first: cargo build -p whmm-backend --example fake_native_patch_helper (looked above {})", exe.display()))
}

fn manifest(id: &str, on_failure: Option<&str>) -> Vec<u8> {
    let mut manifest = json!({
        "format": "wh3-native-patch",
        "format_version": 2,
        "package": { "id": id, "version": "1.0.0", "name": id },
        "requires_loader": { "min_version": "2.0.0", "capabilities": ["blocks.v1", "fixups.v1", "win64-unwind.v1", "startup-activation.v1", "signatures.v2"] },
        "target": { "id": "game", "filename": "Warhammer3.exe", "machine": "amd64" },
        "lifecycle": { "apply": "startup", "before": "game_initialization", "change": "restart", "lifetime": "process" },
        "allocation_policy": { "type": "module_window", "module": "game", "min_rva": "after_image", "max_rva_exclusive": "0x80000000" },
        "requires": [], "conflicts": [], "claims": [],
        "blocks": [{ "id": "state", "size": 32, "alignment": 16, "protection": "rw", "source": { "zero": true } }],
        "symbols": {}, "guards": [], "writes": [], "fixups": [], "runtime_functions": [], "signatures": [],
    });
    if let Some(policy) = on_failure {
        manifest["on_failure"] = json!(policy);
    }
    manifest.to_string().into_bytes()
}

/// A mod in the data folder that carries a native patch (`on_failure: "warn"` makes it optional).
fn patch_mod(fixture: &Fixture, file: &str, id: &str, on_failure: Option<&str>) -> Value {
    write_pack(
        &fixture.data.join(file),
        vec![(
            &format!("whmm_patches/{id}.wh3patch.json"),
            manifest(id, on_failure),
        )],
    );
    keep(&fixture.data.join(file), file);
    mod_json(file, &fixture.data, true, true)
}

/// The fake helper behind a wrapper that names the fixture root, and the attempts it plays.
fn install_helper(fixture: &Fixture, attempts: Value) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(
        fixture.root.join("patch-mode.json"),
        json!({ "attempts": attempts }).to_string(),
    )
    .unwrap();
    let wrapper = fixture.root.join("helper-source/WH3NativePatchHelper.exe");
    std::fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/bash\nexport WHMM_INERT_PATCH_ROOT='{root}'\nexport WHMM_INERT_PATCH_RECORD='{root}/patch-helper-calls.jsonl'\nexec '{helper}' \"$@\"\n",
            root = fixture.root.display(),
            helper = fake_helper_binary().display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    // The launch copies the helper into the user data folder by hash. A copy that is still open for writing in a
    // forked child of another test thread cannot be executed yet (ETXTBSY), so the copy is made here and waited for.
    let copy = fixture
        .root
        .join("userdata/nativePatchHelper/WH3NativePatchHelper.exe");
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    std::fs::copy(&wrapper, &copy).unwrap();
    for path in [&wrapper, &copy] {
        let deadline = Instant::now() + Duration::from_secs(5);
        while let Err(error) = std::process::Command::new(path)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
        {
            assert!(
                error.raw_os_error() == Some(26) && Instant::now() < deadline,
                "{error}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    wrapper
}

fn native_env(fixture: &Fixture, helper: &Path) -> LaunchEnv {
    LaunchEnv {
        native_patch_helper: Some(helper.to_owned()),
        native_patch_platform: Some("win32".to_owned()),
        ..super::prep_tests::env_of(fixture)
    }
}

fn helper_events(fixture: &Fixture) -> Vec<Value> {
    std::fs::read_to_string(fixture.root.join("patch-helper-calls.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// The golden's helper records with the volatile parts (run ids, paths) left out.
fn trimmed(events: &[Value], fixture: Option<&Fixture>) -> Vec<Value> {
    events
        .iter()
        .map(|event| {
            let mut event = event.clone();
            if event["event"] == "start" {
                let plan = &mut event["plan"];
                plan["runId"] = json!("<run>");
                for key in ["targetPath", "targetWorkingDirectory"] {
                    let text = plan[key].as_str().unwrap_or_default().to_owned();
                    let text = match fixture {
                        Some(fixture) => fixture.normalise(&text),
                        None => text.replace("\\\\", "/").replace('\\', "/"),
                    };
                    plan[key] = json!(text);
                }
                let cwd = event["cwd"].as_str().unwrap_or_default().to_owned();
                event["cwd"] = json!(match fixture {
                    Some(fixture) => fixture.normalise(&cwd),
                    None => cwd.replace("\\\\", "/").replace('\\', "/"),
                });
                event["args"] = event["args"].clone();
                if let Some(object) = event.as_object_mut() {
                    object.remove("runFolderRelative");
                }
            }
            if event["event"] == "release-signal" {
                event["text"] = json!("<run>");
            }
            event
        })
        .collect()
}

/// A golden log line of a staged case, where this fixture loads the mod from the data folder.
fn golden_native_logs(case: &Value) -> Vec<String> {
    golden_logs(case)
        .into_iter()
        .filter(|line| !line.starts_with("Cleaned ") && !line.starts_with("Prepared "))
        .map(|line| line.replace("whmm_copied_mods", "data"))
        .collect()
}

fn golden_toasts(case: &Value) -> Vec<String> {
    case["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["name"] == "addToast")
        .flat_map(|event| {
            event["payload"]["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m.as_str().unwrap().to_owned())
        })
        .collect()
}

fn run_folder_count(fixture: &Fixture) -> usize {
    std::fs::read_dir(fixture.root.join("userdata/nativePatchRuns"))
        .map(|entries| entries.count())
        .unwrap_or(0)
}

fn golden_helper(case: &Value) -> Vec<Value> {
    let events: Vec<Value> = case["nativePatchHelper"].as_array().unwrap().clone();
    trimmed(&events, None)
        .into_iter()
        .map(|mut event| {
            if let Some(object) = event.as_object_mut() {
                object.remove("runFolderRelative");
            }
            event
        })
        .collect()
}

#[tokio::test]
async fn a_required_patch_is_applied_by_the_helper_which_starts_the_game() {
    let fixture = Fixture::new("patch-started", true);
    let helper = install_helper(&fixture, json!([{ "mode": "release" }]));
    let mods = vec![patch_mod(&fixture, "t6-patch.pack", "t6.abort.patch", None)];
    let (result, outcome) = fixture
        .launch(
            fixture.request(mods, json!({}), None),
            native_env(&fixture, &helper),
        )
        .await;
    assert!(result.started, "{result:?} {:?}", fixture.logs());
    assert!(outcome.started);
    let golden = golden();
    let case = &golden["rendererLaunches"]["native-patch-started"];
    let logs: Vec<String> = fixture
        .logs()
        .iter()
        .map(|line| fixture.normalise(line))
        .collect();
    assert_eq!(logs, golden_native_logs(case));
    // The helper starts the game, not the launch: the fake game never ran.
    assert!(case["fakeGame"].is_null());
    assert!(!fixture.game.join("fake-game-record.json").exists());
    assert_eq!(
        trimmed(&helper_events(&fixture), Some(&fixture)),
        golden_helper(case)
    );
    // The run files of a started helper are removed.
    assert_eq!(run_folder_count(&fixture), 0);
    assert!(fixture.toasts().is_empty());
}

#[tokio::test]
async fn of_two_packs_with_the_same_patch_and_script_the_first_listed_wins_as_in_the_game() {
    const SCRIPT: &str = "script/_lib/mod/shared.lua";
    let fixture = Fixture::new("patch-order", true);
    let helper = install_helper(&fixture, json!([{ "mode": "release" }]));
    let pack = |file: &str, script: &[u8], required: &[u8]| {
        let mut manifest: Value = serde_json::from_slice(&manifest("t6.same.patch", None)).unwrap();
        manifest["assets"] = json!([{ "id": "shared", "type": "pack_entry", "required": true, "virtual_path": SCRIPT, "sha256": whmm_native_patches::hashing::sha256_hex(required) }]);
        write_pack(
            &fixture.data.join(file),
            vec![
                ("whmm_patches/same.wh3patch.json", manifest.to_string().into_bytes()),
                (SCRIPT, script.to_vec()),
            ],
        );
        keep(&fixture.data.join(file), file);
        mod_json(file, &fixture.data, true, true)
    };
    // Only the first pack's patch with the first pack's script can be planned.
    let mods = vec![
        pack("!a.pack", b"-- second", b"-- in no pack"),
        pack("!!a.pack", b"-- first", b"-- first"),
    ];
    let (result, _) = fixture
        .launch(
            fixture.request(mods, json!({}), None),
            native_env(&fixture, &helper),
        )
        .await;
    assert!(result.started, "{result:?} {:?}", fixture.logs());
    assert!(helper_events(&fixture).iter().any(|event| event["event"] == "start"));
}

#[tokio::test]
async fn an_optional_patch_the_helper_rejects_is_skipped_and_the_game_starts_unpatched() {
    let fixture = Fixture::new("patch-warn", true);
    let helper = install_helper(
        &fixture,
        json!([{ "mode": "fail", "message": "Inert helper rejected the optional package.", "failedPackageIds": ["t6.warn.patch"] }]),
    );
    let mods = vec![patch_mod(
        &fixture,
        "t6-patch-warn.pack",
        "t6.warn.patch",
        Some("warn"),
    )];
    let (result, _) = fixture
        .launch(
            fixture.request(mods, json!({}), None),
            native_env(&fixture, &helper),
        )
        .await;
    assert!(result.started, "{result:?} {:?}", fixture.logs());
    let golden = golden();
    let case = &golden["rendererLaunches"]["native-patch-warn-skipped-unpatched"];
    let logs: Vec<String> = fixture
        .logs()
        .iter()
        .map(|line| fixture.normalise(line))
        .collect();
    assert_eq!(logs, golden_native_logs(case));
    assert_eq!(fixture.toasts(), golden_toasts(case));
    // The plain launch of the fake game with the plain arguments.
    let (args, _, file, _) = fixture.recorded_launch();
    assert_eq!(
        (args, file),
        (
            vec!["used_mods.txt;".to_owned()],
            "used_mods.txt".to_owned()
        )
    );
    assert_eq!(
        trimmed(&helper_events(&fixture), Some(&fixture)),
        golden_helper(case)
    );
    assert_eq!(run_folder_count(&fixture), 0);
}

#[tokio::test]
async fn a_failed_optional_patch_is_dropped_and_the_helper_retries_with_the_rest() {
    let fixture = Fixture::new("patch-retry", true);
    let helper = install_helper(
        &fixture,
        json!([
            { "mode": "fail", "message": "Inert helper rejected the optional package.", "failedPackageIds": ["t6.warn.patch"] },
            { "mode": "release" }
        ]),
    );
    let mods = vec![
        patch_mod(&fixture, "t6-patch.pack", "t6.abort.patch", None),
        patch_mod(
            &fixture,
            "t6-patch-warn.pack",
            "t6.warn.patch",
            Some("warn"),
        ),
    ];
    let (result, _) = fixture
        .launch(
            fixture.request(mods, json!({}), None),
            native_env(&fixture, &helper),
        )
        .await;
    assert!(result.started, "{result:?} {:?}", fixture.logs());
    let golden = golden();
    let case = &golden["rendererLaunches"]["native-patch-warn-retry-started"];
    let logs: Vec<String> = fixture
        .logs()
        .iter()
        .map(|line| fixture.normalise(line))
        .collect();
    assert_eq!(logs, golden_native_logs(case));
    assert_eq!(fixture.toasts(), golden_toasts(case));
    assert!(!fixture.game.join("fake-game-record.json").exists());
    assert_eq!(
        trimmed(&helper_events(&fixture), Some(&fixture)),
        golden_helper(case)
    );
    assert_eq!(run_folder_count(&fixture), 0);
}

#[tokio::test]
async fn a_required_patch_the_helper_rejects_stops_the_launch() {
    let fixture = Fixture::new("patch-abort", true);
    let helper = install_helper(
        &fixture,
        json!([{ "mode": "fail", "message": "Inert helper rejected the required package." }]),
    );
    let mods = vec![patch_mod(&fixture, "t6-patch.pack", "t6.abort.patch", None)];
    let (result, outcome) = fixture
        .launch(
            fixture.request(mods, json!({}), None),
            native_env(&fixture, &helper),
        )
        .await;
    assert!(!result.started);
    let golden = golden();
    let case = &golden["rendererLaunches"]["native-patch-abort-failed"];
    let logs: Vec<String> = fixture
        .logs()
        .iter()
        .map(|line| fixture.normalise(line))
        .collect();
    assert_eq!(logs, golden_native_logs(case));
    assert_eq!(fixture.toasts(), golden_toasts(case));
    // The outcome carries the user message the toast showed.
    assert_eq!(
        outcome.message.as_deref(),
        Some(golden_toasts(case)[0].as_str())
    );
    assert!(!fixture.game.join("fake-game-record.json").exists());
    // The helper confirmed it stopped: its run files are removed.
    assert_eq!(run_folder_count(&fixture), 0);
}

#[tokio::test]
async fn a_helper_that_cannot_confirm_it_stopped_keeps_its_files() {
    let fixture = Fixture::new("patch-unconfirmed", true);
    let helper = install_helper(
        &fixture,
        json!([{ "mode": "fail", "message": "Inert helper could not confirm termination.", "terminationConfirmed": false }]),
    );
    let mods = vec![patch_mod(&fixture, "t6-patch.pack", "t6.abort.patch", None)];
    let (result, _) = fixture
        .launch(
            fixture.request(mods, json!({}), None),
            native_env(&fixture, &helper),
        )
        .await;
    assert!(!result.started);
    let golden = golden();
    let case = &golden["rendererLaunches"]["native-patch-termination-unconfirmed"];
    let logs: Vec<String> = fixture
        .logs()
        .iter()
        .map(|line| fixture.normalise(line))
        .collect();
    assert_eq!(logs, golden_native_logs(case));
    assert_eq!(fixture.toasts(), golden_toasts(case));
    // Retained: the run folder (and, from T6a4, the staged mods).
    assert_eq!(run_folder_count(&fixture), 1);
}

#[tokio::test]
async fn a_helper_that_exits_without_a_status_fails_the_launch() {
    let fixture = Fixture::new("patch-exited", true);
    let helper = install_helper(&fixture, json!([{ "mode": "exit", "exitCode": 3 }]));
    let mods = vec![patch_mod(&fixture, "t6-patch.pack", "t6.abort.patch", None)];
    let (result, _) = fixture
        .launch(
            fixture.request(mods, json!({}), None),
            native_env(&fixture, &helper),
        )
        .await;
    assert!(!result.started);
    let golden = golden();
    let case = &golden["rendererLaunches"]["native-patch-helper-exited"];
    let logs: Vec<String> = fixture
        .logs()
        .iter()
        .map(|line| fixture.normalise(line))
        .collect();
    assert_eq!(logs, golden_native_logs(case));
    assert_eq!(fixture.toasts(), golden_toasts(case));
    assert_eq!(run_folder_count(&fixture), 0);
}

#[tokio::test]
async fn quitting_while_the_helper_holds_the_game_cancels_the_helper() {
    let fixture = Fixture::new("patch-quit", true);
    let helper = install_helper(&fixture, json!([{ "mode": "hold" }]));
    let mods = vec![patch_mod(&fixture, "t6-patch.pack", "t6.abort.patch", None)];
    let backend = fixture.backend.clone();
    let events_path = fixture.root.join("patch-helper-calls.jsonl");
    let quit = async {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !std::fs::read_to_string(&events_path)
            .is_ok_and(|text| text.contains("\"event\":\"hold\""))
        {
            assert!(Instant::now() < deadline, "the helper never held the game");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // The application quits.
        backend.cancel_launch();
    };
    let ((result, outcome), ()) = tokio::join!(
        fixture.launch(
            fixture.request(mods, json!({}), None),
            native_env(&fixture, &helper)
        ),
        quit
    );
    assert_eq!(result, StartGameResult::failed(CANCELED_MESSAGE));
    assert_eq!(outcome.message.as_deref(), Some(CANCELED_MESSAGE));
    // The helper was told to cancel (so it ends the game it holds), reported that it stopped, and left no run files.
    let events = helper_events(&fixture);
    let decision = events
        .iter()
        .find(|event| event["event"] == "decision")
        .expect("a decision");
    assert_eq!(decision["decision"], "cancel");
    assert!(events
        .iter()
        .any(|event| event["event"] == "status" && event["state"] == "failed"));
    assert!(!events.iter().any(|event| event["state"] == "released"));
    assert_eq!(run_folder_count(&fixture), 0);
    assert!(fixture.toasts().is_empty(), "{:?}", fixture.toasts());
    assert!(!fixture.game.join("fake-game-record.json").exists());
}

#[tokio::test]
async fn a_launch_without_patches_never_needs_the_helper() {
    let fixture = Fixture::new("patch-none", true);
    // A helper that is not there: a launch with no native patch must not look for it.
    let missing = fixture.root.join("no-helper/WH3NativePatchHelper.exe");
    let mods = vec![mod_json("plain.pack", &fixture.data, true, true)];
    write_pack(
        &fixture.data.join("plain.pack"),
        vec![("script\\a.lua", b"a".to_vec())],
    );
    let (result, _) = fixture
        .launch(
            fixture.request(mods, json!({}), None),
            native_env(&fixture, &missing),
        )
        .await;
    assert!(result.started, "{result:?} {:?}", fixture.logs());
    let (args, _, _, _) = fixture.recorded_launch();
    assert_eq!(args, ["used_mods.txt;"]);
}
