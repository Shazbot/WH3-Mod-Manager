// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Tests of the T6a4 Workshop staging section (`launch_staging.rs`) through `start_game` against the T6-0 fake game, the
//! inert asset host (`examples/fake_asset_host.rs`) and the recorded Electron baseline
//! (`test/launch-baseline/windows-electron-4248e2e1.json`). Disposable fixtures only. Unix only; the tests need the
//! examples: `cargo build -p whmm-backend --example fake_game --example fake_asset_host`.
use super::prep_tests::{env_of, install_schema, normal, vanilla_packs, write_pack};
use super::*;

fn fixture_pack(path: &Path) {
    write_pack(
        path,
        vec![(
            "variantmeshes/fixture.variantmeshdefinition",
            b"<VARIANT_MESH />\n".to_vec(),
        )],
    );
}

#[tokio::test]
async fn startup_cleanup_is_owned_by_rust_and_skips_process_probe_for_unknown_games() {
    let fixture = Fixture::new("startup-cleanup", true);
    fixture.backend.shared.app.txn(|tx| tx.set("currentGame", "unknown-game".into()));
    let staging = fixture.game.join("whmm_copied_mods");
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("stale.pack"), b"stale").unwrap();

    fixture
        .backend
        .app()
        .check_workshop_staging_cleanup_on_startup(true, Some(fixture.game.to_string_lossy().as_ref()))
        .await
        .unwrap();

    assert!(!staging.exists());
    assert_eq!(
        fixture.backend.app().workshop_staging_cleanup_info(),
        json!({ "pending": false, "gamePath": null })
    );
}

/// A Workshop mod `t6-fixture.pack` in `<content>/1`.
fn workshop_mod(fixture: &Fixture, name: &str) -> Value {
    let directory = fixture.content.join("1");
    let pack = directory.join(name);
    std::fs::create_dir_all(&directory).unwrap();
    if !pack.exists() {
        fixture_pack(&pack);
    }
    let mut value = mod_json(name, &directory, true, false);
    value["workshopId"] = json!("1");
    value
}

/// The launch speaks the language of the app: the golden is English.
fn english(fixture: &Fixture) {
    fixture
        .backend
        .shared
        .app
        .txn(|tx| tx.set("currentLanguage", "en".into()));
}

fn progress_of(fixture: &Fixture) -> Vec<Value> {
    fixture.sent("workshopModStagingProgress")
}

/// The golden's progress events of `case`, the run id as `<run-1>`.
fn golden_progress(case: &str) -> Vec<Value> {
    named(golden_events(case))
}

fn golden_events(case: &str) -> Vec<Value> {
    golden()["rendererLaunches"][case]["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["name"] == "workshopModStagingProgress")
        .map(|event| event["payload"].clone())
        .collect()
}

fn named(events: Vec<Value>) -> Vec<Value> {
    events
        .into_iter()
        .map(|mut event| {
            if event["runId"] == "run-1" {
                event["runId"] = json!("<run-1>");
            }
            // The size of the synthetic pack is not part of the contract.
            if let Some(object) = event.as_object_mut() {
                object.remove("bytesCopied");
                object.remove("totalBytes");
            }
            event
        })
        .collect()
}

fn options(extra: Value) -> Value {
    let mut base = json!({ "workshopModStagingMode": "copy" });
    for (key, value) in extra.as_object().unwrap() {
        base[key] = value.clone();
    }
    base
}

fn staged_request(fixture: &Fixture, mods: Vec<Value>, extra: Value) -> StartGameRequest {
    english(fixture);
    let text = json!({ "mods": mods, "options": options(extra), "runId": "run-1" }).to_string();
    let _ = fixture;
    StartGameRequest::from_json(&text).unwrap()
}

fn launch_logs(fixture: &Fixture) -> Vec<String> {
    fixture
        .logs()
        .iter()
        .map(|line| normal(fixture, line))
        .collect()
}

fn golden_launch_logs(case: &str) -> Vec<String> {
    golden_logs(&golden()["rendererLaunches"][case])
}

fn golden_mod_list_of(case: &str) -> String {
    super::prep_tests::golden_text(
        golden()["rendererLaunches"][case]["fakeGame"]["mod_list"]["text"]
            .as_str()
            .unwrap(),
    )
}

/// The fake asset host behind the name the optimizer insists on.
fn inert_host(fixture: &Fixture) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let exe = std::env::current_exe().unwrap();
    let host = exe
        .ancestors()
        .map(|dir| dir.join("examples").join("fake_asset_host"))
        .find(|path| path.is_file())
        .expect("build the fake asset host: cargo build -p whmm-backend --example fake_asset_host");
    let dir = fixture.root.join("host");
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("WH3AssetHost.exe");
    std::fs::write(
        &script,
        format!(
            "#!/bin/bash\nexport WHMM_INERT_HOST_RECORD=\"{}\"\nexec \"{}\" \"$@\"\n",
            dir.join("calls.jsonl").display(),
            host.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

fn host_calls(fixture: &Fixture) -> Vec<String> {
    std::fs::read_to_string(fixture.root.join("host/calls.jsonl"))
        .map(|text| {
            text.lines()
                .map(|line| {
                    serde_json::from_str::<Value>(line).unwrap()["command"]
                        .as_str()
                        .unwrap()
                        .to_owned()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The vanilla packs, a manifest and the schema the optimizer session needs.
fn optimizer_world(fixture: &Fixture) -> LaunchEnv {
    install_schema(fixture);
    vanilla_packs(fixture, vec![]);
    std::fs::write(
        fixture.data.join("manifest.txt"),
        "data.pack\ndata_script.pack\ndb.pack\n",
    )
    .unwrap();
    fixture.backend.shared.app.txn(|tx| {
        tx.set(
            "allVanillaPackNames",
            Json::parse(r#"["data.pack","data_script.pack","db.pack"]"#).unwrap(),
        );
    });
    LaunchEnv {
        asset_host: Some(inert_host(fixture)),
        ..env_of(fixture)
    }
}

#[tokio::test]
async fn copy_staging_reproduces_the_golden_trace() {
    let fixture = Fixture::new("stage-copy", true);
    let mods = vec![workshop_mod(&fixture, "t6-fixture.pack")];
    let (result, outcome) = fixture
        .launch(staged_request(&fixture, mods, json!({})), env_of(&fixture))
        .await;
    assert!(result.started, "{result:?} {:?}", fixture.logs());
    assert!(outcome.started);
    assert_eq!(
        named(progress_of(&fixture)),
        golden_progress("staging-copy")
    );
    assert_eq!(launch_logs(&fixture), golden_launch_logs("staging-copy"));
    let (_, _, _, list) = fixture.recorded_launch();
    assert_eq!(normal(&fixture, &list), golden_mod_list_of("staging-copy"));
    assert!(fixture
        .game
        .join("whmm_copied_mods/t6-fixture.pack")
        .is_file());
    assert_eq!(
        result.staging_cleanup, None,
        "no cleanup without the option"
    );
    assert!(fixture
        .backend
        .app()
        .workshop_staging_cleanup_game_path()
        .is_none());
}

#[tokio::test]
async fn symlink_staging_reproduces_the_golden_trace() {
    let fixture = Fixture::new("stage-symlink", true);
    let mods = vec![workshop_mod(&fixture, "t6-fixture.pack")];
    let request = staged_request(
        &fixture,
        mods,
        json!({ "workshopModStagingMode": "symlink" }),
    );
    let (result, _) = fixture.launch(request, env_of(&fixture)).await;
    assert!(result.started, "{result:?} {:?}", fixture.logs());
    assert_eq!(
        named(progress_of(&fixture)),
        golden_progress("staging-symlink")
    );
    assert_eq!(launch_logs(&fixture), golden_launch_logs("staging-symlink"));
    let link = fixture.game.join("whmm_copied_mods/t6-fixture.pack");
    assert!(std::fs::symlink_metadata(link)
        .unwrap()
        .file_type()
        .is_symlink());
}

#[tokio::test]
async fn compression_staging_reproduces_the_golden_trace() {
    let fixture = Fixture::new("stage-compress", true);
    let mods = vec![workshop_mod(&fixture, "t6-fixture.pack")];
    let request = staged_request(
        &fixture,
        mods,
        json!({ "compressWorkshopModsOnStart": true, "isRigidModelV2CompressionEnabled": true }),
    );
    let (result, _) = fixture.launch(request, env_of(&fixture)).await;
    assert!(result.started, "{result:?} {:?}", fixture.logs());
    let ours = named(progress_of(&fixture));
    let golden = golden_progress("staging-compress");
    let stages = |events: &[Value]| -> Vec<String> {
        let mut stages: Vec<String> = events
            .iter()
            .map(|event| format!("{}/{}", event["status"], event["stage"]))
            .collect();
        stages.dedup();
        stages
    };
    assert_eq!(stages(&ours), stages(&golden), "{ours:#?}");
    assert_eq!(
        launch_logs(&fixture),
        golden_launch_logs("staging-compress")
    );
}

#[tokio::test]
async fn a_cancel_before_staging_ends_the_launch_like_the_golden_cancel() {
    let fixture = Fixture::new("stage-cancel", true);
    let mods = vec![workshop_mod(&fixture, "t6-fixture.pack")];
    let backend = fixture.backend.clone();
    let mut env = env_of(&fixture);
    env.checkpoint = Some(Arc::new(move |step: &str| {
        if step == "captured" {
            // The window that started the launch cancels: the other windows cannot.
            backend
                .app()
                .cancel_workshop_staging(r#"{"runId":"other","senderId":"7"}"#);
            backend
                .app()
                .cancel_workshop_staging(r#"{"runId":"run-1","senderId":"8"}"#);
            backend
                .app()
                .cancel_workshop_staging(r#"{"runId":"run-1","senderId":"7"}"#);
        }
    }));
    let text =
        json!({ "mods": mods, "options": options(json!({})), "runId": "run-1", "senderId": "7" })
            .to_string();
    let (result, outcome) = fixture
        .launch(StartGameRequest::from_json(&text).unwrap(), env)
        .await;
    assert!(!result.started);
    assert_eq!(
        result.message.as_deref(),
        Some("Workshop mod staging canceled.")
    );
    assert_eq!(
        outcome.message.as_deref(),
        Some("Workshop mod staging canceled.")
    );
    assert_eq!(
        named(progress_of(&fixture)),
        golden_progress("staging-cancel")
    );
    assert!(fixture.logs().is_empty() && fixture.toasts().is_empty());
    assert!(!fixture.game.join("whmm_copied_mods").exists());
    assert!(!fixture.game.join("used_mods.txt").exists());
    assert!(fixture
        .backend
        .shared
        .app
        .launch
        .staging
        .active_for_test()
        .is_none());
}

#[tokio::test]
async fn a_closed_requesting_window_cancels_the_staging_without_an_event() {
    let fixture = Fixture::new("stage-destroyed", true);
    let mods = vec![workshop_mod(&fixture, "t6-fixture.pack")];
    let backend = fixture.backend.clone();
    let mut env = env_of(&fixture);
    env.checkpoint = Some(Arc::new(move |step: &str| {
        if step == "captured" {
            // Another window going away changes nothing; the requesting one ends the launch.
            backend.app().cancel_workshop_staging(
                r#"{"runId":"run-1","senderId":"8","senderDestroyed":true}"#,
            );
            backend.app().cancel_workshop_staging(
                r#"{"runId":"run-1","senderId":"7","senderDestroyed":true}"#,
            );
        }
    }));
    let text =
        json!({ "mods": mods, "options": options(json!({})), "runId": "run-1", "senderId": "7" })
            .to_string();
    let (result, _) = fixture
        .launch(StartGameRequest::from_json(&text).unwrap(), env)
        .await;
    assert!(!result.started);
    assert!(progress_of(&fixture)
        .iter()
        .all(|event| event["status"] != "canceling"));
    assert!(!fixture.game.join("whmm_copied_mods").exists());
    assert!(!fixture.game.join("used_mods.txt").exists());
}

#[tokio::test]
async fn the_cleanup_owed_after_the_game_exits_is_recorded_and_the_staged_mods_stay() {
    let fixture = Fixture::new("stage-cleanup", true);
    let mods = vec![workshop_mod(&fixture, "t6-fixture.pack")];
    let request = staged_request(
        &fixture,
        mods,
        json!({ "cleanUpWorkshopModStagingAfterGameExit": true }),
    );
    let (result, _) = fixture.launch(request, env_of(&fixture)).await;
    assert!(result.started, "{result:?}");
    let game_path = fixture.game.to_string_lossy().into_owned();
    assert_eq!(
        result.staging_cleanup,
        Some(StagingCleanup {
            pending: true,
            game_path: Some(game_path.clone())
        })
    );
    assert_eq!(
        fixture.backend.app().workshop_staging_cleanup_game_path(),
        Some(game_path)
    );
    assert!(fixture
        .game
        .join("whmm_copied_mods/t6-fixture.pack")
        .is_file());
    assert_eq!(
        named(progress_of(&fixture)),
        golden_progress("staging-cleanup-on-exit")
    );
}

#[tokio::test]
async fn a_missing_game_executable_after_staging_cleans_the_staged_mods() {
    let fixture = Fixture::new("stage-missing-exe", false);
    let mods = vec![workshop_mod(&fixture, "t6-fixture.pack")];
    let (result, outcome) = fixture
        .launch(staged_request(&fixture, mods, json!({})), env_of(&fixture))
        .await;
    assert!(!result.started);
    assert_eq!(outcome.message, result.message);
    let case = "missing-executable-after-staging";
    assert_eq!(named(progress_of(&fixture)), golden_progress(case));
    assert_eq!(launch_logs(&fixture), golden_launch_logs(case));
    assert!(!fixture.game.join("whmm_copied_mods").exists());
    assert_eq!(
        result.staging_cleanup,
        Some(StagingCleanup {
            pending: false,
            game_path: None
        })
    );
}

#[tokio::test]
async fn a_game_that_exits_with_an_error_after_staging_cleans_the_staged_mods() {
    let fixture = Fixture::new("stage-exit-37", true);
    std::fs::write(fixture.game.join("exit-code"), "37").unwrap();
    let mods = vec![workshop_mod(&fixture, "t6-fixture.pack")];
    let (result, _) = fixture
        .launch(staged_request(&fixture, mods, json!({})), env_of(&fixture))
        .await;
    assert!(!result.started);
    let case = "nonzero-exit-after-staging";
    assert_eq!(named(progress_of(&fixture)), golden_progress(case));
    assert_eq!(launch_logs(&fixture), golden_launch_logs(case));
    assert!(!fixture.game.join("whmm_copied_mods").exists());
}

#[tokio::test]
async fn a_blocked_staging_destination_fails_the_launch_without_a_cleanup() {
    let fixture = Fixture::new("stage-blocked", true);
    std::fs::write(fixture.game.join("whmm_copied_mods"), b"a file in the way").unwrap();
    let mods = vec![workshop_mod(&fixture, "t6-fixture.pack")];
    let (result, outcome) = fixture
        .launch(staged_request(&fixture, mods, json!({})), env_of(&fixture))
        .await;
    assert!(!result.started);
    let case = "staging-destination-blocked";
    let golden_events = golden_progress(case);
    let mut ours = named(progress_of(&fixture));
    // The golden's failed event carries the localized message in `detail` and `error`.
    assert_eq!(ours.len(), golden_events.len(), "{ours:#?}");
    let normalise = |event: &mut Value| {
        for key in ["detail", "error"] {
            if let Some(text) = event[key].as_str() {
                event[key] = json!(normal(&fixture, text));
            }
        }
    };
    ours.iter_mut().for_each(normalise);
    let mut golden_normal = golden_events;
    golden_normal.iter_mut().for_each(|event| {
        for key in ["detail", "error"] {
            if let Some(text) = event[key].as_str() {
                event[key] = json!(text.replace("\\\\", "/").replace('\\', "/"));
            }
        }
    });
    assert_eq!(ours, golden_normal);
    assert_eq!(launch_logs(&fixture), golden_launch_logs(case));
    assert_eq!(
        outcome.message.as_deref().map(|m| normal(&fixture, m)),
        Some(launch_logs(&fixture)[0].clone())
    );
    assert!(
        fixture.game.join("whmm_copied_mods").is_file(),
        "the blocker is untouched"
    );
}

#[tokio::test]
async fn a_second_staging_launch_is_refused_and_the_first_is_untouched() {
    let fixture = Fixture::new("stage-second", true);
    let mods = vec![workshop_mod(&fixture, "t6-fixture.pack")];
    // The shell's own staging run (the foreground optimizer) blocks the launch.
    let text = json!({ "mods": mods, "options": options(json!({})), "runId": "run-2", "externalStagingRun": true }).to_string();
    let (result, outcome) = fixture
        .launch(
            StartGameRequest::from_json(&text).unwrap(),
            env_of(&fixture),
        )
        .await;
    assert!(!result.started);
    let message = "Another Workshop mod staging launch is already in progress.";
    assert_eq!(outcome.message.as_deref(), Some(message));
    let events = progress_of(&fixture);
    assert_eq!(
        events,
        [json!({
            "runId": "run-2", "status": "failed", "stage": "preparing", "completedMods": 0, "totalMods": 0,
            "detail": message, "error": "alreadyRunning"
        })]
    );
    assert!(!fixture.game.join("whmm_copied_mods").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_concurrent_staging_launch_gets_the_already_running_card() {
    let fixture = Fixture::new("stage-concurrent", true);
    let mods = vec![workshop_mod(&fixture, "t6-fixture.pack")];
    let release = Arc::new(tokio::sync::Notify::new());
    let reached = Arc::new(tokio::sync::Notify::new());
    let mut env = env_of(&fixture);
    let (inner_release, inner_reached) = (release.clone(), reached.clone());
    env.checkpoint = Some(Arc::new(move |step: &str| {
        if step == "captured" {
            inner_reached.notify_one();
            let wait = inner_release.clone();
            // The first launch waits here, on its own thread, until the second one was refused.
            let handle = tokio::runtime::Handle::current();
            tokio::task::block_in_place(|| handle.block_on(wait.notified()));
        }
    }));
    let first = {
        let request = staged_request(&fixture, mods.clone(), json!({}));
        let backend = fixture.backend.clone();
        let env = env.clone();
        tokio::spawn(async move { start_game(&backend, request, env).await })
    };
    reached.notified().await;
    let text = json!({ "mods": mods, "options": options(json!({})), "runId": "run-2" }).to_string();
    let second = start_game(
        &fixture.backend,
        StartGameRequest::from_json(&text).unwrap(),
        env_of(&fixture),
    )
    .await;
    assert!(!second.started);
    release.notify_one();
    let first = first.await.unwrap();
    assert!(first.started, "{first:?}");
    let events = named(progress_of(&fixture));
    let golden = golden_progress("launch-concurrent-staging-run");
    let refused: Vec<&Value> = events.iter().filter(|e| e["runId"] == "run-2").collect();
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0]["error"], "alreadyRunning");
    assert_eq!(refused[0]["detail"], golden[1]["detail"]);
}

#[cfg(test)]
mod optimizer {
    use super::*;

    async fn launch_optimized(
        fixture: &Fixture,
        env: LaunchEnv,
        extra: Value,
        skip_first: bool,
    ) -> StartGameResult {
        let mods = vec![workshop_mod(fixture, "t6-visual.pack")];
        let mut env = env;
        if skip_first {
            let backend = fixture.backend.clone();
            env.checkpoint = Some(Arc::new(move |step: &str| {
                if step == "captured" {
                    backend
                        .app()
                        .skip_workshop_optimization(r#"{"runId":"run-1"}"#);
                }
            }));
        }
        let mut extra = extra;
        extra["optimizeWorkshopModsOnStart"] = json!(true);
        let (result, _) = fixture
            .launch(staged_request(fixture, mods, extra), env)
            .await;
        result
    }

    fn report_mods(fixture: &Fixture) -> Vec<Value> {
        let reports = fixture.backend_events("workshop_optimizer_run_report");
        let report: Value = serde_json::from_str(
            reports.last().expect("a run report")["reportJson"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        report["mods"].as_array().unwrap().clone()
    }

    #[tokio::test]
    async fn skipping_the_optimizer_reports_the_user_skip() {
        let fixture = Fixture::new("opt-skip", true);
        let env = optimizer_world(&fixture);
        let result = launch_optimized(&fixture, env, json!({}), true).await;
        assert!(result.started, "{result:?} {:?}", fixture.logs());
        let golden = golden()["rendererLaunches"]["optimizer-skip"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["name"] == "workshopOptimizerRunReport")
            .unwrap()["payload"]["mods"]
            .clone();
        assert_eq!(json!(report_mods(&fixture)), golden);
        assert!(host_calls(&fixture).iter().all(|call| call != "optimize"));
        assert_eq!(launch_logs(&fixture), golden_launch_logs("optimizer-skip"));
    }

    #[tokio::test]
    async fn the_optimizer_runs_the_inert_host_then_hits_its_alias_on_the_repeat() {
        let fixture = Fixture::new("opt-run", true);
        let env = optimizer_world(&fixture);
        let result = launch_optimized(&fixture, env.clone(), json!({}), false).await;
        assert!(result.started, "{result:?} {:?}", fixture.logs());
        let golden = golden();
        let run = &golden["rendererLaunches"]["optimizer-inert-run"]["events"];
        let golden_mods = |case: &str| -> Value {
            golden["rendererLaunches"][case]["events"]
                .as_array()
                .unwrap()
                .iter()
                .find(|event| event["name"] == "workshopOptimizerRunReport")
                .unwrap()["payload"]["mods"]
                .clone()
        };
        let _ = run;
        let ours = report_mods(&fixture);
        assert_eq!(ours[0]["status"], "alreadyOptimal", "{ours:#?}");
        assert_eq!(
            ours[0]["name"],
            golden_mods("optimizer-inert-run")[0]["name"]
        );
        assert_eq!(
            host_calls(&fixture),
            ["check-dds", "version", "optimize"],
            "{:?}",
            fixture.logs()
        );
        assert_eq!(
            result.last_optimizer_run_text.as_deref(),
            Some("1 mod optimized: \u{2212}0 MB, ~0 fewer draw calls")
        );
        assert_eq!(
            fixture.sent("workshopOptimizerLastRun"),
            [json!("1 mod optimized: \u{2212}0 MB, ~0 fewer draw calls")]
        );
        assert_eq!(
            fixture.backend.app().last_optimizer_run_text().as_deref(),
            result.last_optimizer_run_text.as_deref()
        );
        let stages = |events: Vec<Value>| -> Vec<String> {
            let mut stages: Vec<String> = events
                .iter()
                .map(|event| format!("{}/{}", event["status"], event["stage"]))
                .collect();
            stages.dedup();
            stages
        };
        assert_eq!(
            stages(named(progress_of(&fixture))),
            stages(golden_progress("optimizer-inert-run"))
        );
        assert_eq!(
            launch_logs(&fixture),
            golden_launch_logs("optimizer-inert-run")
        );

        // The repeat reuses the cache: the host is not asked again.
        let _ = std::fs::remove_file(fixture.game.join("fake-game-record.json"));
        fixture.sink.main.lock().unwrap().clear();
        let again = launch_optimized(&fixture, env, json!({}), false).await;
        assert!(again.started, "{again:?} {:?}", fixture.logs());
        assert_eq!(
            host_calls(&fixture),
            ["check-dds", "version", "optimize", "check-dds", "version"]
        );
        assert_eq!(
            report_mods(&fixture)[0]["status"],
            golden_mods("optimizer-inert-repeat")[0]["status"]
        );
        assert_eq!(
            report_mods(&fixture)[0]["skipReason"],
            golden_mods("optimizer-inert-repeat")[0]["skipReason"]
        );
        assert_eq!(
            launch_logs(&fixture),
            golden_launch_logs("optimizer-inert-repeat")
        );
    }

    #[tokio::test]
    async fn an_asset_host_that_cannot_be_found_toasts_and_launches_with_plain_copies() {
        let fixture = Fixture::new("opt-nohost", true);
        let env = LaunchEnv {
            asset_host: Some(fixture.root.join("missing/WH3AssetHost.exe")),
            ..env_of(&fixture)
        };
        // Neither the environment nor the repository has a host in the test: the explicit path is the only candidate.
        if crate::app::launch_resources::asset_host(env.asset_host.as_deref(), "", false).is_some() {
            return;
        }
        let result = launch_optimized(&fixture, env, json!({}), false).await;
        assert!(result.started, "{result:?}");
        // Off Windows the toast also says why.
        let why = if cfg!(windows) { "" } else { " This feature is available only on Windows." };
        assert_eq!(
            fixture.toasts(),
            [format!("The mod optimizer is unavailable; mods are copied without optimization.{why}")]
        );
    }
}
