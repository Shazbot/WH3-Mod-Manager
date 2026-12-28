// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Tests of the launch core (`launch.rs`) against the T6-0 fake game (`examples/fake_game.rs`) in a disposable game
//! folder, with the recorded Electron baseline (`test/launch-baseline/windows-electron-4248e2e1.json`) as the golden.
//! Nothing here starts the real game or Steam. The fake game is an example binary: run `cargo test -p whmm-backend`
//! (not only `--lib`) or `cargo build -p whmm-backend --example fake_game` first.
#![cfg_attr(not(unix), expect(dead_code, reason = "helpers of the Unix-only flow and staging tests"))]
use super::*;
use crate::app::state::test_support::{facts, temp_dir};
use crate::events::{EventSink, WindowTarget};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
struct TestSink {
    main: Mutex<Vec<(String, String)>>,
    /// The events that are not window channels (`workshop_optimizer_run_report`...).
    backend: Mutex<Vec<(String, String)>>,
    exits: AtomicUsize,
}

impl EventSink for TestSink {
    fn emit(&self, name: &str, payload_json: String) {
        self.backend
            .lock()
            .unwrap()
            .push((name.to_owned(), payload_json));
    }

    fn emit_window(&self, target: WindowTarget, channel: &str, payload_json: String) {
        if target == WindowTarget::Main {
            self.main
                .lock()
                .unwrap()
                .push((channel.to_owned(), payload_json));
        }
    }


    fn exit_requested(&self) {
        self.exits.fetch_add(1, Ordering::SeqCst);
    }
}

#[cfg(unix)]
fn fake_game_binary() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let found = exe
        .ancestors()
        .map(|dir| dir.join("examples").join("fake_game"))
        .find(|path| path.is_file());
    found.unwrap_or_else(|| panic!("build the fake game first: cargo build -p whmm-backend --example fake_game (looked above {})", exe.display()))
}

/// A wrapper that runs the fake game under the game's executable name (so the process check sees it), with the
/// record file, exit code and optional hold read from files beside it. Unix only: the tests that start it are not
/// built on Windows (the golden itself was recorded there with the real exe copy).
#[cfg(unix)]
fn write_game_wrapper(game: &Path, fake: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let script = format!(
        "#!/bin/bash\n\
         dir=\"$(dirname \"$0\")\"\n\
         export WHMM_FAKE_GAME_RECORD=\"$dir/fake-game-record.json\"\n\
         [ -f \"$dir/exit-code\" ] && export WHMM_FAKE_GAME_EXIT_CODE=\"$(cat \"$dir/exit-code\")\"\n\
         if [ -f \"$dir/hold\" ]; then export WHMM_FAKE_GAME_STOP_FILE=\"$dir/stop\"; export WHMM_FAKE_GAME_WAIT_SECONDS=8; fi\n\
         exec -a \"$0\" \"{}\" \"$@\"\n",
        fake.display()
    );
    let path = game.join("Warhammer3.exe");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

struct Fixture {
    root: PathBuf,
    game: PathBuf,
    data: PathBuf,
    content: PathBuf,
    backend: Backend,
    sink: Arc<TestSink>,
}

impl Fixture {
    fn new(tag: &str, with_game: bool) -> Self {
        let root = temp_dir(tag);
        let game = root.join("game");
        let data = game.join("data");
        let content = root.join("content");
        for dir in [&game, &data, &content, &root.join("userdata")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        #[cfg(unix)]
        if with_game {
            write_game_wrapper(&game, &fake_game_binary());
        }
        #[cfg(not(unix))]
        let _ = with_game;
        let sink = Arc::new(TestSink::default());
        let backend = Backend::new("test", sink.clone());
        let state = &backend.shared.app;
        state
            .init_with(facts(&root.join("userdata")), true, true)
            .unwrap();
        state.send_api_exists().unwrap();
        let paths = whmm_core::json::Json::parse(
            &json!({ "wh3": { "gamePath": game.to_string_lossy(), "dataFolder": data.to_string_lossy() } }).to_string(),
        )
        .unwrap();
        state.txn(|tx| {
            tx.set("currentGame", "wh3".into());
            tx.set("gamesToGameFolderPaths", paths);
        });
        sink.main.lock().unwrap().clear();
        Self {
            root,
            game,
            data,
            content,
            backend,
            sink,
        }
    }

    fn env(&self) -> LaunchEnv {
        LaunchEnv {
            platform: LaunchPlatform::Direct,
            early_exit_ms: 2000,
            check_process_list: false,
            close_delay: Duration::from_millis(100),
            ..LaunchEnv::production()
        }
    }

    fn request(&self, mods: Vec<Value>, options: Value, save: Option<&str>) -> StartGameRequest {
        let text = json!({ "mods": mods, "options": options, "saveName": save }).to_string();
        StartGameRequest::from_json(&text).unwrap()
    }

    async fn launch(
        &self,
        request: StartGameRequest,
        env: LaunchEnv,
    ) -> (StartGameResult, LaunchOutcome) {
        let mut waiter = self.backend.shared.app_control.wait_for_outcome();
        let result = start_game(&self.backend, request, env).await;
        let outcome = tokio::time::timeout(Duration::from_secs(5), &mut waiter.rx)
            .await
            .expect("an outcome")
            .expect("an open channel");
        assert!(
            !self.backend.shared.app_control.launch_in_progress(),
            "the launch flag is cleared"
        );
        (result, outcome)
    }

    fn sent(&self, channel: &str) -> Vec<Value> {
        self.sink
            .main
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == channel)
            .map(|(_, json)| serde_json::from_str(json).unwrap())
            .collect()
    }

    /// The payloads of the backend event `name` (not window channels), in order.
    fn backend_events(&self, name: &str) -> Vec<Value> {
        self.sink
            .backend
            .lock()
            .unwrap()
            .iter()
            .filter(|(event, _)| event == name)
            .map(|(_, json)| serde_json::from_str(json).unwrap())
            .collect()
    }

    fn logs(&self) -> Vec<String> {
        self.sent("handleLog")
            .into_iter()
            .map(|line| line.as_str().unwrap().to_owned())
            .collect()
    }

    fn toasts(&self) -> Vec<String> {
        self.sent("addToast")
            .iter()
            .flat_map(|toast| {
                toast["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|m| m.as_str().unwrap().to_owned())
            })
            .collect()
    }

    fn record(&self) -> Value {
        // A game still running at the early-exit limit counts as started; its record may land a moment later.
        let path = self.game.join("fake-game-record.json");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !path.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        serde_json::from_slice(&std::fs::read(path).expect("the fake game ran")).unwrap()
    }

    /// The fake game's record in the golden's shape: argv, working directory, mod-list file and text.
    fn recorded_launch(&self) -> (Vec<String>, String, String, String) {
        let record = self.record();
        let args = record["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_owned())
            .collect();
        let bytes: Vec<u8> = record["mod_list"]["bytes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b.as_u64().unwrap() as u8)
            .collect();
        (
            args,
            record["current_dir"].as_str().unwrap().to_owned(),
            record["mod_list"]["file"].as_str().unwrap().to_owned(),
            String::from_utf8(bytes).unwrap(),
        )
    }

    /// Replaces the fixture root, as the baseline recorder does, and unifies the separators.
    fn normalise(&self, text: &str) -> String {
        text.replace(&*self.root.to_string_lossy(), "<fixture>")
            .replace("\\\\", "/")
            .replace('\\', "/")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn golden() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../test/launch-baseline/windows-electron-4248e2e1.json");
    serde_json::from_slice(&std::fs::read(path).expect("the launch baseline golden")).unwrap()
}

/// The golden's `handleLog` lines (not the startup one), with separators unified.
fn golden_logs(case: &Value) -> Vec<String> {
    case["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["name"] == "handleLog" && event["payload"] != "API now exists")
        .map(|event| {
            event["payload"]
                .as_str()
                .unwrap()
                .replace("\\\\", "/")
                .replace('\\', "/")
        })
        .collect()
}

fn mod_json(name: &str, directory: &Path, enabled: bool, in_data: bool) -> Value {
    json!({
        "name": name,
        "humanName": "",
        "path": directory.join(name).to_string_lossy(),
        "modDirectory": directory.to_string_lossy(),
        "isEnabled": enabled,
        "isInData": in_data,
        "isInModding": false,
    })
}

/// Empty packs for the enabled mods that have no file: a WH3 launch indexes every final pack for native patches (and
/// fails on a missing one, as the TypeScript did).
fn write_missing_packs(mods: &[Value]) {
    for m in mods {
        let path = Path::new(m["path"].as_str().unwrap());
        if m["isEnabled"] == true && !path.exists() {
            prep_tests::write_pack(path, vec![]);
        }
    }
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap().to_owned())
        .collect()
}

#[cfg(unix)]
mod game {
    use super::*;

    #[tokio::test]
    async fn plain_launch_reproduces_the_golden() {
        let fixture = Fixture::new("plain", true);
        let (result, outcome) = fixture
            .launch(fixture.request(vec![], json!({}), None), fixture.env())
            .await;
        assert_eq!(result, StartGameResult::started());
        assert_eq!(
            outcome,
            LaunchOutcome {
                started: true,
                message: None
            }
        );
        let golden = golden();
        let case = &golden["rendererLaunches"]["plain-launch"];
        let (args, current_dir, file, text) = fixture.recorded_launch();
        let expected = &case["fakeGame"];
        assert_eq!(args, strings(&expected["args"]));
        assert_eq!(file, expected["mod_list"]["file"].as_str().unwrap());
        assert_eq!(text, expected["mod_list"]["text"].as_str().unwrap());
        assert_eq!(fixture.normalise(&current_dir), "<fixture>/game");
        assert_eq!(
            expected["current_dir"].as_str().unwrap().replace('\\', "/"),
            "<fixture>/game"
        );
        let logs: Vec<String> = fixture
            .logs()
            .iter()
            .map(|line| fixture.normalise(line))
            .collect();
        assert_eq!(logs, golden_logs(case));
        assert!(fixture.toasts().is_empty());
    }

    #[tokio::test]
    async fn a_named_save_adds_the_startup_arguments_like_the_golden() {
        let fixture = Fixture::new("save", true);
        let (result, _) = fixture
            .launch(
                fixture.request(vec![], json!({}), Some("T6 fake launch")),
                fixture.env(),
            )
            .await;
        assert!(result.started);
        let golden = golden();
        let case = &golden["rendererLaunches"]["named-save"];
        let (args, _, file, text) = fixture.recorded_launch();
        assert_eq!(
            args,
            [
                "game_startup_mode",
                "campaign_load",
                "T6 fake launch",
                ";",
                "used_mods.txt;"
            ]
        );
        assert_eq!(args, strings(&case["fakeGame"]["args"]));
        assert_eq!(
            (file.as_str(), text.as_str()),
            (
                "used_mods.txt",
                case["fakeGame"]["mod_list"]["text"].as_str().unwrap()
            )
        );
        let logs: Vec<String> = fixture
            .logs()
            .iter()
            .map(|line| fixture.normalise(line))
            .collect();
        assert_eq!(logs, golden_logs(case));
    }

    #[tokio::test]
    async fn the_mod_list_is_sorted_filtered_and_lists_working_directories() {
        let fixture = Fixture::new("modlist", true);
        let mods = vec![
            mod_json("w.pack", &fixture.content, true, false),
            mod_json("off.pack", &fixture.content, false, false),
            mod_json("a.pack", &fixture.data, true, true),
        ];
        write_missing_packs(&mods);
        let (result, _) = fixture
            .launch(fixture.request(mods, json!({}), None), fixture.env())
            .await;
        assert!(result.started, "{result:?}");
        let (_, _, file, text) = fixture.recorded_launch();
        assert_eq!(file, "used_mods.txt");
        let content = fixture.content.to_string_lossy();
        assert_eq!(
            text,
            format!("add_working_directory \"{content}\";\nmod \"a.pack\";\nmod \"w.pack\";")
        );
    }

    #[tokio::test]
    async fn oddly_typed_mods_and_options_launch_by_the_javascript_rules() {
        let fixture = Fixture::new("odd-input", true);
        let with = |name: &str, changes: Value| {
            let mut value = mod_json(name, &fixture.content, true, false);
            for (key, change) in changes.as_object().unwrap() {
                value[key.as_str()] = change.clone();
            }
            value
        };
        let mut unmarked = mod_json("unmarked.pack", &fixture.content, true, false);
        unmarked.as_object_mut().unwrap().remove("isEnabled");
        let mods = vec![
            with("text.pack", json!({ "isEnabled": "false", "isInModding": 0, "isInData": "", "sourceKind": "" })),
            with("zero.pack", json!({ "isEnabled": 0 })),
            with("empty.pack", json!({ "isEnabled": "" })),
            unmarked,
            with("pinned.pack", json!({ "loadOrder": 0 })),
            with("unpinned.pack", json!({ "loadOrder": "0", "humanName": null })),
        ];
        for m in &mods {
            prep_tests::write_pack(Path::new(m["path"].as_str().unwrap()), vec![]);
        }
        let options = json!({
            "isClosedOnPlay": "0",
            "workshopModStagingMode": "COPY",
            "isSkipIntroMoviesEnabled": 0,
            "isLuaSocketEnabled": "",
            "packDataOverwrites": "false",
            "userFlowOptions": null,
        });
        let (result, _) = fixture
            .launch(fixture.request(mods, options, None), fixture.env())
            .await;
        assert!(result.started, "{result:?}");
        let (_, _, _, text) = fixture.recorded_launch();
        let content = fixture.content.to_string_lossy();
        assert_eq!(
            text,
            format!("add_working_directory \"{content}\";\nmod \"pinned.pack\";\nmod \"text.pack\";\nmod \"unpinned.pack\";")
        );
        assert!(fixture.sent("workshopModStagingProgress").is_empty());
        tokio::time::timeout(Duration::from_secs(5), async {
            while fixture.sink.exits.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("closes on play");
    }

    #[tokio::test]
    async fn an_unwritable_used_mods_falls_back_to_my_mods_like_the_golden() {
        let fixture = Fixture::new("fallback", true);
        // A directory in the way makes `used_mods.txt` unwritable, as the baseline fixture did.
        std::fs::create_dir(fixture.game.join("used_mods.txt")).unwrap();
        let (result, _) = fixture
            .launch(fixture.request(vec![], json!({}), None), fixture.env())
            .await;
        assert!(result.started);
        let golden = golden();
        let case = &golden["rendererLaunches"]["mod-list-fallback"];
        let (args, _, file, _) = fixture.recorded_launch();
        assert_eq!(
            (args, file.as_str()),
            (vec!["my_mods.txt;".to_owned()], "my_mods.txt")
        );
        let logs: Vec<String> = fixture
            .logs()
            .iter()
            .map(|line| fixture.normalise(line))
            .collect();
        assert_eq!(logs, golden_logs(case));
    }

    #[tokio::test]
    async fn both_mod_list_files_unwritable_ends_the_launch_without_a_toast_like_the_golden() {
        let fixture = Fixture::new("unwritable", true);
        std::fs::create_dir(fixture.game.join("used_mods.txt")).unwrap();
        std::fs::create_dir(fixture.game.join("my_mods.txt")).unwrap();
        let (result, outcome) = fixture
            .launch(fixture.request(vec![], json!({}), None), fixture.env())
            .await;
        assert_eq!(result, StartGameResult::failed(STOPPED_MESSAGE));
        assert_eq!(
            outcome,
            LaunchOutcome {
                started: false,
                message: Some(STOPPED_MESSAGE.to_owned())
            }
        );
        // The golden also ends after "writing used_mods.txt" (it has no fallback line: both writes failed there too).
        let golden_lines = golden_logs(&golden()["rendererLaunches"]["mod-list-unwritable"]);
        assert_eq!(golden_lines, ["writing used_mods.txt"]);
        assert_eq!(&fixture.logs()[..1], &golden_lines[..]);
        assert!(fixture.toasts().is_empty());
        assert!(!fixture.game.join("fake-game-record.json").exists());
    }

    #[tokio::test]
    async fn a_running_game_is_refused_before_anything_is_written() {
        let fixture = Fixture::new("running-flag", true);
        fixture.backend.shared.app.set_game_running(true);
        fixture.sink.main.lock().unwrap().clear();
        let (result, outcome) = fixture
            .launch(fixture.request(vec![], json!({}), None), fixture.env())
            .await;
        assert_eq!(
            result,
            StartGameResult::failed(GAME_ALREADY_RUNNING_MESSAGE)
        );
        assert_eq!(
            outcome,
            LaunchOutcome {
                started: false,
                message: Some(GAME_ALREADY_RUNNING_MESSAGE.to_owned())
            }
        );
        let golden = golden();
        let case = &golden["rendererLaunches"]["already-running"];
        assert_eq!(fixture.logs(), golden_logs(case));
        assert_eq!(fixture.toasts(), [GAME_ALREADY_RUNNING_MESSAGE]);
        assert!(!fixture.game.join("used_mods.txt").exists());
        assert!(!fixture.game.join("fake-game-record.json").exists());
    }

    #[tokio::test]
    async fn a_running_game_process_is_refused_even_before_the_poll_notices() {
        let fixture = Fixture::new("running-process", true);
        std::fs::write(fixture.game.join("hold"), "").unwrap();
        let mut game = std::process::Command::new(fixture.game.join("Warhammer3.exe"))
            .current_dir(&fixture.game)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while launch_io::find_game_processes("Warhammer3.exe", "linux")
            .map_or(true, |pids| pids.is_empty())
        {
            assert!(
                Instant::now() < deadline,
                "the held fake game never showed in the process list"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let mut env = fixture.env();
        env.check_process_list = true;
        let (result, _) = fixture
            .launch(fixture.request(vec![], json!({}), None), env)
            .await;
        std::fs::write(fixture.game.join("stop"), "").unwrap();
        game.wait().unwrap();
        assert_eq!(
            result,
            StartGameResult::failed(GAME_ALREADY_RUNNING_MESSAGE)
        );
        assert!(!fixture.game.join("used_mods.txt").exists());
    }

    #[tokio::test]
    async fn a_missing_executable_fails_with_a_toast_after_the_mod_list_is_written() {
        let fixture = Fixture::new("noexe", false);
        let (result, outcome) = fixture
            .launch(fixture.request(vec![], json!({}), None), fixture.env())
            .await;
        let message = format!(
            "Game executable not found: {}",
            fixture.game.join("Warhammer3.exe").display()
        );
        assert_eq!(result, StartGameResult::failed(message.clone()));
        assert_eq!(
            outcome,
            LaunchOutcome {
                started: false,
                message: Some(message.clone())
            }
        );
        assert_eq!(fixture.toasts(), std::slice::from_ref(&message));
        assert_eq!(
            fixture.logs(),
            ["writing used_mods.txt".to_owned(), message]
        );
        assert!(fixture.game.join("used_mods.txt").exists());
    }

    #[tokio::test]
    async fn an_early_nonzero_exit_fails_like_the_golden() {
        let fixture = Fixture::new("exit37", true);
        std::fs::write(fixture.game.join("exit-code"), "37").unwrap();
        let (result, outcome) = fixture
            .launch(fixture.request(vec![], json!({}), None), fixture.env())
            .await;
        let message = "Unable to launch the game. direct: exited with code 37";
        assert_eq!(result, StartGameResult::failed(message));
        assert_eq!(
            outcome,
            LaunchOutcome {
                started: false,
                message: Some(message.to_owned())
            }
        );
        let golden = golden();
        let golden_lines = golden_logs(&golden["rendererLaunches"]["nonzero-exit-after-staging"]);
        assert!(golden_lines.contains(&message.to_owned()));
        assert_eq!(fixture.toasts(), [message]);
        assert_eq!(fixture.logs().last().map(String::as_str), Some(message));
        assert_eq!(fixture.record()["args"], json!(["used_mods.txt;"]));
    }

    #[tokio::test]
    async fn a_second_launch_while_one_is_in_progress_is_refused_and_the_first_keeps_its_outcome() {
        let fixture = Fixture::new("concurrent", true);
        let mut held = fixture
            .backend
            .shared
            .app_control
            .try_begin_launch()
            .expect("the first launch");
        let result = start_game(
            &fixture.backend,
            fixture.request(vec![], json!({}), None),
            fixture.env(),
        )
        .await;
        assert_eq!(result, StartGameResult::failed(LAUNCH_IN_PROGRESS_MESSAGE));
        assert_eq!(fixture.toasts(), [LAUNCH_IN_PROGRESS_MESSAGE]);
        assert!(
            fixture
                .backend
                .shared
                .app_control
                .status_launch_in_progress(),
            "the first launch still owns the flag"
        );
        assert!(!fixture.game.join("used_mods.txt").exists());
        held.report(LaunchOutcome {
            started: false,
            message: Some("done".into()),
        });
        drop(held);
        let (result, _) = fixture
            .launch(fixture.request(vec![], json!({}), None), fixture.env())
            .await;
        assert!(result.started, "{result:?}");
    }

    #[tokio::test]
    async fn two_overlapping_launches_start_the_game_once() {
        let fixture = Fixture::new("overlap", true);
        std::fs::write(fixture.game.join("hold"), "").unwrap();
        let (first, second) = tokio::join!(
            start_game(
                &fixture.backend,
                fixture.request(vec![], json!({}), None),
                fixture.env()
            ),
            start_game(
                &fixture.backend,
                fixture.request(vec![], json!({}), None),
                fixture.env()
            ),
        );
        std::fs::write(fixture.game.join("stop"), "").unwrap();
        let started = [&first, &second]
            .iter()
            .filter(|result| result.started)
            .count();
        assert_eq!(started, 1, "{first:?} {second:?}");
        let refused = [&first, &second]
            .into_iter()
            .find(|result| !result.started)
            .unwrap();
        assert_eq!(
            refused.message.as_deref(),
            Some(LAUNCH_IN_PROGRESS_MESSAGE),
            "{refused:?}"
        );
    }

    #[tokio::test]
    async fn cancelling_stops_the_launch_before_the_mod_list_is_written() {
        let fixture = Fixture::new("cancel", true);
        let backend = fixture.backend.clone();
        let mut env = fixture.env();
        env.checkpoint = Some(Arc::new(move |step| {
            if step == "before-mod-list" {
                backend.cancel_launch();
            }
        }));
        let (result, outcome) = fixture
            .launch(fixture.request(vec![], json!({}), None), env)
            .await;
        assert_eq!(result, StartGameResult::failed(CANCELED_MESSAGE));
        assert!(!outcome.started);
        assert!(!fixture.game.join("used_mods.txt").exists());
        assert!(!fixture.game.join("fake-game-record.json").exists());
    }

    #[tokio::test]
    async fn the_game_or_folders_changing_during_the_launch_stops_it_before_the_process_starts() {
        let fixture = Fixture::new("changed", true);
        let backend = fixture.backend.clone();
        let mut env = fixture.env();
        env.checkpoint = Some(Arc::new(move |step| {
            if step == "before-start" {
                backend.shared.app.txn(|tx| {
                    tx.set("currentGame", "wh2".into());
                });
            }
        }));
        let (result, _) = fixture
            .launch(fixture.request(vec![], json!({}), None), env)
            .await;
        assert!(!result.started);
        assert!(result
            .message
            .unwrap()
            .contains("changed while preparing the launch"));
        assert!(!fixture.game.join("fake-game-record.json").exists());
    }

    #[tokio::test]
    async fn close_on_play_asks_the_shell_to_exit_after_the_delay() {
        let fixture = Fixture::new("close", true);
        let mut env = fixture.env();
        env.close_delay = Duration::from_millis(600);
        let (result, _) = fixture
            .launch(
                fixture.request(vec![], json!({ "isClosedOnPlay": true }), None),
                env,
            )
            .await;
        assert!(result.started);
        assert_eq!(
            fixture.sink.exits.load(Ordering::SeqCst),
            0,
            "not before the delay"
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while fixture.sink.exits.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < deadline, "no exit request");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(fixture.sink.exits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_quit_during_the_close_on_play_wait_cancels_the_exit() {
        let fixture = Fixture::new("close-cancel", true);
        let mut env = fixture.env();
        env.close_delay = Duration::from_secs(60);
        let (result, _) = fixture
            .launch(
                fixture.request(vec![], json!({ "isClosedOnPlay": true }), None),
                env,
            )
            .await;
        assert!(result.started);
        fixture.backend.cancel_launch();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(fixture.sink.exits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn steam_appid_is_written_for_attila_and_a_failure_only_warns() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new("appid", true);
        let attila = fixture.root.join("attila");
        std::fs::create_dir_all(attila.join("data")).unwrap();
        let exe = attila.join("Attila.exe");
        std::fs::write(
            &exe,
            std::fs::read(fixture.game.join("Warhammer3.exe")).unwrap(),
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let paths = whmm_core::json::Json::parse(
            &json!({ "attila": { "gamePath": attila.to_string_lossy(), "dataFolder": attila.join("data").to_string_lossy() } }).to_string(),
        )
        .unwrap();
        fixture.backend.shared.app.txn(|tx| {
            tx.set("currentGame", "attila".into());
            tx.set("gamesToGameFolderPaths", paths);
        });
        let (result, _) = fixture
            .launch(fixture.request(vec![], json!({}), None), fixture.env())
            .await;
        assert!(result.started, "{result:?}");
        assert_eq!(
            std::fs::read_to_string(attila.join("steam_appid.txt")).unwrap(),
            "325610"
        );
        assert!(fixture.toasts().is_empty());
        // A directory in the way: a warning toast and log line, the launch goes on.
        std::fs::remove_file(attila.join("steam_appid.txt")).unwrap();
        std::fs::create_dir(attila.join("steam_appid.txt")).unwrap();
        fixture.sink.main.lock().unwrap().clear();
        let (result, _) = fixture
            .launch(fixture.request(vec![], json!({}), None), fixture.env())
            .await;
        assert!(result.started, "{result:?}");
        assert_eq!(fixture.toasts().len(), 1);
        assert!(fixture.toasts()[0].starts_with("Could not write steam_appid.txt ("));
        assert!(fixture
            .logs()
            .iter()
            .any(|line| line.starts_with("Could not write steam_appid.txt (")));
    }
}

#[cfg(unix)]
mod linux {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A fake `steam`, `flatpak`, `snap` or `protontricks-launch`: records its argv (base64 lines, like the baseline's
    /// `fake-launcher.sh`), answers the flatpak/snap availability probe with `<name>.probe` and a launch with
    /// `<name>.exit`, and never starts anything.
    const LAUNCHER: &str = "#!/bin/sh\n\
        name=${0##*/}\ndir=$(dirname \"$0\")\n\
        if [ \"$1\" = info ] || [ \"$1\" = list ]; then\n\
        if [ -f \"$dir/$name.sleep\" ]; then sleep 5; fi\n\
        exit \"$(cat \"$dir/$name.probe\" 2>/dev/null || echo 0)\"; fi\n\
        { printf '%s\\n' \"$name\"; for arg in \"$@\"; do printf '%s' \"$arg\" | base64 | tr -d '\\n'; printf '\\n'; done; } > \"$dir/launch.record\"\n\
        exit \"$(cat \"$dir/$name.exit\" 2>/dev/null || echo 0)\"\n";

    struct Bins {
        dir: PathBuf,
    }

    fn base64_decode(text: &str) -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut bytes = Vec::new();
        let (mut buffer, mut bits) = (0u32, 0u32);
        for byte in text.bytes().filter(|byte| *byte != b'=') {
            buffer = (buffer << 6) | ALPHABET.iter().position(|c| *c == byte).unwrap() as u32;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                bytes.push((buffer >> bits) as u8);
                buffer &= (1 << bits) - 1;
            }
        }
        String::from_utf8(bytes).unwrap()
    }

    impl Bins {
        fn new(fixture: &Fixture, name: &str, present: &[&str], non_executable: &[&str]) -> Self {
            let dir = fixture.root.join("bins").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            for launcher in present {
                let path = dir.join(launcher);
                std::fs::write(&path, LAUNCHER).unwrap();
                let mode = if non_executable.contains(launcher) {
                    0o644
                } else {
                    0o755
                };
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            }
            Self { dir }
        }

        fn set(&self, file: &str, value: &str) {
            std::fs::write(self.dir.join(file), value).unwrap();
        }

        fn record(&self) -> Option<(String, Vec<String>)> {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !self.dir.join("launch.record").exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            let text = std::fs::read_to_string(self.dir.join("launch.record")).ok()?;
            let mut lines = text.lines();
            let command = lines.next()?.to_owned();
            Some((command, lines.map(base64_decode).collect()))
        }
    }

    struct Case {
        name: &'static str,
        present: &'static [&'static str],
        save: Option<&'static str>,
        non_executable: &'static [&'static str],
        /// `(launcher, probe exit code)`.
        probes: &'static [(&'static str, &'static str)],
        launch_exit: Option<&'static str>,
    }

    const fn case(name: &'static str, present: &'static [&'static str]) -> Case {
        Case {
            name,
            present,
            save: None,
            non_executable: &[],
            probes: &[],
            launch_exit: None,
        }
    }

    fn cases() -> Vec<Case> {
        vec![
            case("steam-native", &["steam"]),
            Case {
                save: Some("my save;1"),
                ..case("steam-save-name", &["steam"])
            },
            // The baseline's fake launcher answered every call, probes included, with the one exit code.
            Case {
                probes: &[("flatpak", "9")],
                launch_exit: Some("9"),
                ..case(
                    "steam-exits-nonzero",
                    &["steam", "flatpak", "protontricks-launch"],
                )
            },
            Case {
                non_executable: &["steam"],
                ..case("steam-not-executable", &["steam", "protontricks-launch"])
            },
            case("flatpak-only", &["flatpak"]),
            Case {
                probes: &[("flatpak", "1")],
                ..case("flatpak-probe-fails", &["flatpak", "protontricks-launch"])
            },
            case("snap-only", &["snap"]),
            Case {
                probes: &[("snap", "1")],
                ..case("snap-probe-fails", &["snap"])
            },
            case("protontricks-only", &["protontricks-launch"]),
            case(
                "all-launchers-priority",
                &["steam", "flatpak", "snap", "protontricks-launch"],
            ),
            case("no-launcher", &[]),
        ]
    }

    fn plan_json(plan: &LaunchPlan, fixture: &Fixture, bins: &Bins) -> Value {
        let clean = |text: &str| {
            text.replace(&*bins.dir.to_string_lossy(), "<bin>")
                .replace(&*fixture.root.to_string_lossy(), "<fixture>")
        };
        match plan {
            LaunchPlan::Error(message) => json!({ "kind": "error", "message": message }),
            LaunchPlan::Launch(candidates) => json!({
                "kind": "launch",
                "candidates": candidates.iter().map(|c| json!({
                    "launcher": c.launcher,
                    "command": clean(&c.command),
                    "args": c.args.iter().map(|a| clean(a)).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            }),
        }
    }

    #[tokio::test]
    async fn every_baseline_launcher_case_resolves_and_launches_like_the_golden() {
        let golden = golden();
        let golden_cases = &golden["linuxShellIntegration"]["launch"];
        let all = cases();
        assert_eq!(golden_cases.as_object().unwrap().len(), all.len());
        for case in &all {
            let fixture = Fixture::new(case.name, false);
            let bins = Bins::new(&fixture, case.name, case.present, case.non_executable);
            for (launcher, code) in case.probes {
                bins.set(&format!("{launcher}.probe"), code);
            }
            if let Some(code) = case.launch_exit {
                for launcher in case.present {
                    bins.set(&format!("{launcher}.exit"), code);
                }
            }
            let mut env = fixture.env();
            env.platform = LaunchPlatform::Linux;
            env.search_path = Some(bins.dir.clone().into_os_string());
            let request = PlanRequest {
                executable: fixture
                    .game
                    .join("Warhammer3.exe")
                    .to_string_lossy()
                    .into_owned(),
                steam_id: "1142710".into(),
                mod_list_file: "used_mods.txt".into(),
                save_name: case.save.map(str::to_owned),
            };
            let plan = resolve_launch_plan(&request, &env);
            let actual = plan_json(&plan, &fixture, &bins);
            // The golden's launcher directory is `<fixture>/bins/launch-<name>`; ours is `<bin>`.
            let expected = golden_cases[case.name]["plan"]
                .to_string()
                .replace(&format!("<fixture>/bins/launch-{}", case.name), "<bin>");
            assert_eq!(actual.to_string(), expected, "{}", case.name);

            if let LaunchPlan::Launch(candidates) = plan {
                let result = start_candidates(
                    &fixture.backend,
                    candidates,
                    &fixture.game.to_string_lossy(),
                    env.early_exit_ms,
                )
                .await;
                let golden_result = &golden_cases[case.name]["result"];
                if golden_result["started"] == true {
                    assert_eq!(result, Ok(()), "{}", case.name);
                } else {
                    assert_eq!(
                        result,
                        Err(golden_result["message"].as_str().unwrap().to_owned()),
                        "{}",
                        case.name
                    );
                }
                let (command, args) = bins.record().expect("a launcher ran");
                let golden_record = &golden_cases[case.name]["launcherRecord"];
                assert_eq!(
                    command,
                    golden_record["command"].as_str().unwrap(),
                    "{}",
                    case.name
                );
                let args: Vec<String> = args.iter().map(|arg| fixture.normalise(arg)).collect();
                assert_eq!(args, strings(&golden_record["args"]), "{}", case.name);
            }
        }
    }

    #[tokio::test]
    async fn a_slow_probe_counts_as_unavailable() {
        let fixture = Fixture::new("probe-timeout", false);
        let bins = Bins::new(&fixture, "slow", &["flatpak"], &[]);
        bins.set("flatpak.sleep", "");
        let mut env = fixture.env();
        env.platform = LaunchPlatform::Linux;
        env.search_path = Some(bins.dir.clone().into_os_string());
        env.probe_timeout = Duration::from_millis(200);
        let request = PlanRequest {
            executable: "x".into(),
            steam_id: "1".into(),
            mod_list_file: "used_mods.txt".into(),
            save_name: None,
        };
        let started = Instant::now();
        assert_eq!(
            resolve_launch_plan(&request, &env),
            LaunchPlan::Error(NO_LINUX_LAUNCHER_MESSAGE.to_owned())
        );
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[tokio::test]
    async fn the_whole_launch_goes_through_the_chosen_launcher_with_wine_paths_for_the_working_directories(
    ) {
        let fixture = Fixture::new("linux-e2e", true);
        let bins = Bins::new(&fixture, "e2e", &["steam"], &[]);
        let mut env = fixture.env();
        env.platform = LaunchPlatform::Linux;
        env.search_path = Some(bins.dir.clone().into_os_string());
        let mods = vec![mod_json("w.pack", &fixture.content, true, false)];
        write_missing_packs(&mods);
        let (result, outcome) = fixture
            .launch(fixture.request(mods, json!({}), Some("save one")), env)
            .await;
        assert!(result.started, "{result:?}");
        assert!(outcome.started);
        let (command, args) = bins.record().expect("the launcher ran");
        assert_eq!(command, "steam");
        assert_eq!(
            args,
            [
                "-applaunch",
                "1142710",
                "game_startup_mode",
                "campaign_load",
                "save one",
                ";",
                "used_mods.txt;"
            ]
        );
        let list = std::fs::read_to_string(fixture.game.join("used_mods.txt")).unwrap();
        assert_eq!(
            list,
            format!(
                "add_working_directory \"Z:{}\";\nmod \"w.pack\";",
                fixture.content.display()
            )
        );
        assert_eq!(fixture.logs()[1], "starting game:");
    }

    #[tokio::test]
    async fn no_linux_launcher_is_a_failure_with_a_toast() {
        let fixture = Fixture::new("linux-none", true);
        let bins = Bins::new(&fixture, "none", &[], &[]);
        let mut env = fixture.env();
        env.platform = LaunchPlatform::Linux;
        env.search_path = Some(bins.dir.clone().into_os_string());
        let (result, outcome) = fixture
            .launch(fixture.request(vec![], json!({}), None), env)
            .await;
        assert_eq!(result, StartGameResult::failed(NO_LINUX_LAUNCHER_MESSAGE));
        assert_eq!(outcome.message.as_deref(), Some(NO_LINUX_LAUNCHER_MESSAGE));
        assert_eq!(fixture.toasts(), [NO_LINUX_LAUNCHER_MESSAGE]);
    }
}

#[tokio::test]
async fn a_missing_game_folder_ends_the_launch_silently() {
    let fixture = Fixture::new("nofolder", false);
    fixture.backend.shared.app.txn(|tx| {
        tx.set(
            "gamesToGameFolderPaths",
            whmm_core::json::Json::parse("{\"wh3\":{\"gamePath\":\"\",\"dataFolder\":\"\"}}")
                .unwrap(),
        );
    });
    let (result, outcome) = fixture
        .launch(fixture.request(vec![], json!({}), None), fixture.env())
        .await;
    assert_eq!(result, StartGameResult::failed(STOPPED_MESSAGE));
    assert_eq!(outcome.message.as_deref(), Some(STOPPED_MESSAGE));
    assert!(fixture.toasts().is_empty());
}

#[test]
fn the_working_directory_lines_follow_the_typescript_rules() {
    let make = |name: &str, directory: &str, modding: bool, workshop: bool| LaunchMod {
        name: name.into(),
        path: format!("{directory}/{name}"),
        mod_directory: directory.into(),
        is_in_modding: modding,
        is_workshop: workshop,
        ..LaunchMod::from_json(&whmm_core::json::Json::Null)
    };
    let mods = [
        // A Workshop mod that was staged: no line of its own.
        make("Staged.pack", "/c/1", false, true),
        make("Loose.pack", "/c/2", false, true),
        make("Again.pack", "/c/2", false, true),
        make("InData.pack", "/g/data/", false, false),
        make("Modding.pack", "/g/data/modding", true, false),
        make("Custom.pack", "/f", false, false),
        make("RealData.pack", "/c/3", false, true),
    ];
    let lines = build_working_directory_lines(&WorkingDirectoryInput {
        data_folder: "/g/data",
        destination_path: "/g/whmm_copied_mods",
        staged_mod_names: &["staged.PACK".to_owned()],
        real_data_pack_names: &["realdata.pack".to_owned()],
        path_prefix: "Z:",
        staged_directories: &["/f".to_owned()],
        mods: &mods,
    });
    assert_eq!(
        lines,
        [
            "add_working_directory \"Z:/g/whmm_copied_mods\";",
            "add_working_directory \"Z:/c/2\";"
        ]
    );
    let none = build_working_directory_lines(&WorkingDirectoryInput {
        data_folder: "/g/data",
        destination_path: "/g/whmm_copied_mods",
        staged_mod_names: &[],
        real_data_pack_names: &[],
        path_prefix: "",
        staged_directories: &[],
        mods: &mods[3..5],
    });
    assert!(none.is_empty());
}

#[test]
fn flow_replacements_drop_the_replaced_pack_and_its_held_overwrite() {
    let mods = ["/m/a.pack", "/m/b.pack", "/m/c.pack"]
        .map(str::to_owned)
        .to_vec();
    let entries = [("o_a.pack", "/m/a.pack"), ("o_c.pack", "/m/c.pack")]
        .map(|(name, source)| (name.to_owned(), source.to_owned()))
        .to_vec();
    let replaced: HashSet<String> = ["/m/a.pack".to_owned()].into();
    let (kept_mods, kept_entries) =
        apply_flow_replacements(&mods, |m| m.as_str(), &entries, |e| e.1.as_str(), &replaced);
    assert_eq!(kept_mods, ["/m/b.pack", "/m/c.pack"]);
    assert_eq!(
        kept_entries,
        [("o_c.pack".to_owned(), "/m/c.pack".to_owned())]
    );
    let (all_mods, all_entries) = apply_flow_replacements(
        &mods,
        |m| m.as_str(),
        &entries,
        |e| e.1.as_str(),
        &HashSet::new(),
    );
    assert_eq!((all_mods.len(), all_entries.len()), (3, 2));
}

#[test]
fn the_request_must_have_a_mods_array() {
    assert!(StartGameRequest::from_json("{}").is_err());
    assert!(StartGameRequest::from_json("not json").is_err());
    let request = StartGameRequest::from_json(
        "{\"mods\":[],\"options\":{\"isClosedOnPlay\":true},\"saveName\":\"s\",\"runId\":\"r\"}",
    )
    .unwrap();
    assert!(request.options.closed_on_play);
    assert_eq!(
        (request.save_name.as_deref(), request.run_id.as_deref()),
        (Some("s"), Some("r"))
    );
}

// Unix only: the fake game, host and helper run through bash wrapper scripts.
#[cfg(unix)]
#[path = "launch_flow_tests.rs"]
mod flow_tests;
#[path = "launch_prep_tests.rs"]
mod prep_tests;
// Unix only: the fake game, host and helper run through bash wrapper scripts.
#[cfg(unix)]
#[path = "launch_staging_tests.rs"]
mod staging_tests;

/// `findExecutableOnPath` (`gameLaunch`): a folder of that name is no launcher, a link to one is, empty entries are skipped.
#[cfg(unix)]
#[test]
fn a_launcher_on_the_path_is_a_runnable_file_not_a_folder() {
    use std::os::unix::fs::PermissionsExt;
    let root = temp_dir("on-path");
    let (decoy, real, linked) = (root.join("decoy"), root.join("real"), root.join("linked"));
    std::fs::create_dir_all(decoy.join("steam")).unwrap();
    std::fs::create_dir_all(&real).unwrap();
    std::fs::create_dir_all(&linked).unwrap();
    std::fs::write(real.join("steam"), "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(real.join("steam"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(real.join("steam"), linked.join("steam")).unwrap();
    let find = |folders: &[&Path]| {
        find_executable_on_path("steam", &std::env::join_paths(folders).unwrap())
    };
    assert_eq!(find(&[&decoy, &real]), Some(real.join("steam")));
    assert_eq!(find(&[&decoy]), None);
    assert_eq!(find(&[&linked]), Some(linked.join("steam")));
    assert_eq!(find(&[Path::new(""), Path::new(""), &decoy]), None);
    std::fs::remove_dir_all(root).unwrap();
}

// ---- The Epic Games Store handoff ------------------------------------------------------------------------------

use super::epic_launch::{EpicHost, EpicProcess, Secret};
use crate::launch_io::StartProcessResult;

const CODE: &str = "SECRET-ONE-TIME-CODE";
const EPIC_TAIL: &str = "-eglv2 -AUTH_LOGIN=unused -AUTH_PASSWORD=SECRET-ONE-TIME-CODE -epicapp=base \"-epicusername=Some Name\" -epiclocale=en";

#[derive(Default)]
struct FakeEpicState {
    running: Vec<(EpicProcess, String)>,
    /// What Epic starts once asked.
    on_open: Vec<(EpicProcess, String)>,
    opened: Vec<String>,
    terminated: Vec<u32>,
    started: Vec<(PathBuf, Vec<String>, String, PathBuf)>,
    open_fails: bool,
    start_fails: bool,
    cancel_on_open: Option<Arc<dyn Fn() + Send + Sync>>,
}

#[derive(Default)]
struct FakeEpic(Mutex<FakeEpicState>);

impl EpicHost for FakeEpic {
    fn program_data(&self) -> Option<PathBuf> {
        None
    }
    fn now(&self) -> u64 {
        100
    }
    fn processes_in(&self, _folder: &Path) -> Vec<EpicProcess> {
        // Everything, also what is outside the folder: the handoff must leave that alone.
        self.0.lock().unwrap().running.iter().map(|(process, _)| process.clone()).collect()
    }
    fn command_line(&self, pid: u32) -> Option<Secret> {
        self.0.lock().unwrap().running.iter().find(|(process, _)| process.pid == pid).map(|(_, line)| Secret::new(line.clone()))
    }
    fn terminate(&self, pid: u32) {
        let mut state = self.0.lock().unwrap();
        state.terminated.push(pid);
        state.running.retain(|(process, _)| process.pid != pid);
    }
    fn open_url(&self, url: &str) -> Result<(), String> {
        let cancel = {
            let mut state = self.0.lock().unwrap();
            if state.open_fails {
                return Err("no handler".to_owned());
            }
            state.opened.push(url.to_owned());
            let started = std::mem::take(&mut state.on_open);
            state.running.extend(started);
            state.cancel_on_open.clone()
        };
        if let Some(cancel) = cancel {
            cancel();
        }
        Ok(())
    }
    fn start(&self, executable: &Path, args: &[String], tail: &Secret, cwd: &Path, _early_exit_ms: u32) -> StartProcessResult {
        let mut state = self.0.lock().unwrap();
        state.started.push((executable.to_path_buf(), args.to_vec(), tail.expose().to_owned(), cwd.to_path_buf()));
        if state.start_fails {
            StartProcessResult::Failed { error: "exited with code 3".to_owned(), spawn_failed: false }
        } else {
            StartProcessResult::Started
        }
    }
}

fn epic_fixture(tag: &str, game: &str, exe: &str) -> Fixture {
    let fixture = Fixture::new(tag, false);
    std::fs::write(fixture.game.join(exe), b"").unwrap();
    std::fs::create_dir_all(fixture.game.join(".egstore")).unwrap();
    std::fs::write(fixture.game.join(".egstore/G.mancpn"), r#"{"AppName":"base"}"#).unwrap();
    let paths = whmm_core::json::Json::parse(
        &json!({ game: { "store": "epic", "gamePath": fixture.game.to_string_lossy(), "dataFolder": fixture.data.to_string_lossy(), "contentFolder": "" } }).to_string(),
    )
    .unwrap();
    fixture.backend.shared.app.txn(|tx| {
        tx.set("currentGame", game.into());
        tx.set("gamesToGameFolderPaths", paths);
    });
    fixture
}

fn process(pid: u32, executable: PathBuf, created: u64) -> EpicProcess {
    EpicProcess { pid, executable, created }
}

fn epic_env(fixture: &Fixture, host: &Arc<FakeEpic>) -> LaunchEnv {
    LaunchEnv {
        epic: host.clone(),
        epic_timeout: Duration::from_millis(300),
        epic_poll: Duration::from_millis(10),
        ..fixture.env()
    }
}

/// Nothing the user or a log sees holds Epic's code.
fn assert_no_secret(fixture: &Fixture, result: &StartGameResult) {
    let sent = fixture.sink.main.lock().unwrap().clone();
    let events = fixture.sink.backend.lock().unwrap().clone();
    for (name, payload) in sent.iter().chain(&events) {
        assert!(!payload.contains("SECRET"), "{name}: {payload}");
    }
    assert!(!format!("{result:?}").contains("SECRET"));
}

#[tokio::test]
async fn an_epic_game_is_started_with_the_arguments_epic_gave_its_launcher() {
    let fixture = epic_fixture("epic-launch", "troy", "Troy.exe");
    let nested = fixture.game.join("mods").join("sub");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("nested.pack"), b"p").unwrap();
    let launcher = fixture.game.join("Launcher.exe");
    let line = format!("\"{}\" {EPIC_TAIL}", launcher.display());
    let stale = line.replace(CODE, "SECRET-STALE");
    let outside = fixture.root.join("Launcher.exe");
    let host = Arc::new(FakeEpic::default());
    {
        let mut state = host.0.lock().unwrap();
        state.running = vec![(process(1, launcher.clone(), 50), stale)];
        state.on_open = vec![
            (process(2, outside, 200), line.replace(CODE, "SECRET-OUTSIDE")),
            // Created before the request: not the one that was asked for.
            (process(3, fixture.game.join("old.exe"), 50), line.replace(CODE, "SECRET-OLD")),
            (process(4, fixture.game.join("launcher").join("Launcher.exe"), 200), line.clone()),
        ];
    }
    let mods = vec![json!({ "name": "nested.pack", "path": nested.join("nested.pack"), "modDirectory": nested, "isEnabled": true })];
    let request = fixture.request(mods, json!({}), Some("my save.save"));
    let (result, outcome) = fixture.launch(request, epic_env(&fixture, &host)).await;

    assert!(result.started, "{result:?}");
    assert!(outcome.started);
    let state = host.0.lock().unwrap();
    assert_eq!(state.opened, ["com.epicgames.launcher://apps/base?action=launch&silent=true"]);
    assert_eq!(state.terminated, [1, 4], "the launcher running before, then the one Epic started");
    let (executable, args, tail, cwd) = &state.started[0];
    assert_eq!(executable, &fixture.game.join("Troy.exe"));
    assert_eq!(args, &["game_startup_mode", "campaign_load", "my save.save", ";", "used_mods.txt;"]);
    assert_eq!(tail, EPIC_TAIL);
    assert_eq!(cwd, &fixture.game);
    let list = std::fs::read_to_string(fixture.game.join("used_mods.txt")).unwrap();
    assert!(list.contains(&format!("add_working_directory \"{}\";", nested.display())), "{list}");
    assert!(list.contains("mod \"nested.pack\";"), "{list}");
    assert!(!list.contains("SECRET"));
    assert_no_secret(&fixture, &result);
}

#[tokio::test]
async fn an_epic_launch_reports_why_it_did_not_start() {
    let message = |key: &str| crate::app::launch_i18n::translate("de", key, None, &[]);
    for case in ["timeout", "cancel", "open", "app name", "start"] {
        let fixture = epic_fixture("epic-fail", "rome2", "Rome2.exe");
        let host = Arc::new(FakeEpic::default());
        let line = format!("\"{}\" {EPIC_TAIL}", fixture.game.join("Launcher.exe").display());
        {
            let mut state = host.0.lock().unwrap();
            match case {
                "open" => state.open_fails = true,
                "app name" => std::fs::remove_dir_all(fixture.game.join(".egstore")).unwrap(),
                "start" => {
                    state.start_fails = true;
                    state.on_open = vec![(process(4, fixture.game.join("Launcher.exe"), 200), line.clone())];
                }
                "cancel" => {
                    let shared = fixture.backend.shared.clone();
                    state.cancel_on_open = Some(Arc::new(move || shared.app.launch.cancel()));
                }
                _ => {}
            }
        }
        let request = fixture.request(vec![], json!({}), None);
        let (result, _) = fixture.launch(request, epic_env(&fixture, &host)).await;
        assert!(!result.started, "{case}");
        let text = result.message.clone().unwrap();
        match case {
            "timeout" => assert_eq!(text, message("epicLaunchTimeout")),
            "cancel" => assert_eq!(text, CANCELED_MESSAGE),
            "open" => assert_eq!(text, message("epicOpenFailed")),
            "app name" => assert_eq!(text, message("epicAppNameNotFound")),
            _ => assert_eq!(text, "Unable to launch the game. exited with code 3"),
        }
        assert_eq!(host.0.lock().unwrap().started.len(), usize::from(case == "start"), "{case}");
        assert!(!fixture.game.join("steam_appid.txt").exists(), "no steam_appid.txt for Epic");
        assert_no_secret(&fixture, &result);
    }
}

/// Without a game executable the launch ends after the mod list is written, which is all this reads.
#[tokio::test]
async fn the_low_detail_pack_is_built_once_and_listed_below_every_mod() {
    let fixture = Fixture::new("low-detail", false);
    let mods = vec![mod_json("zzz_mod.pack", &fixture.content.join("1"), true, false)];
    write_missing_packs(&mods);
    let mut texture = vec![0; 128 + 640];
    texture[..4].copy_from_slice(b"DDS ");
    // 32 x 32 DXT1, two levels, in the terrain battle group (dropped as far as the block rule lets it)
    for (at, value) in [(12, 32u32), (16, 32), (28, 2)] {
        texture[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    texture[84..88].copy_from_slice(b"DXT1");
    let metadata = whmm_core::pack_write::PackWriteMetadata {
        game: whmm_core::pack::PackGame::Wh3,
        byte_mask: 1,
        ref_file_count: 0,
        header_buffer: [0; 4],
        dependencies: Vec::new(),
        dependency_bytes: None,
        trailing_bytes: None,
        pack_type: None,
    };
    let entry = whmm_core::pack_write::PackWriteEntry::buffer("terrain\\a.dds", texture, false);
    whmm_core::pack_write::write_raw_pack(fixture.data.join("terrain.pack").to_str().unwrap(), &[entry], &metadata).unwrap();
    std::fs::write(fixture.data.join("manifest.txt"), "terrain.pack\n").unwrap();
    let cache = fixture.root.join("userdata").join("lowDetailAssets");
    let list = || std::fs::read_to_string(fixture.game.join("used_mods.txt")).unwrap();
    let options = json!({ "isLowDetailAssetsEnabled": true });

    for _ in 0..2 {
        fixture.launch(fixture.request(mods.clone(), options.clone(), None), fixture.env()).await;
        let text = list();
        assert!(
            text.ends_with(&format!(
                "\nadd_working_directory \"{}\";\nmod \"zzzz_whmm_low_detail.pack\";",
                cache.display()
            )),
            "{text}"
        );
        assert!(text.find("zzz_mod.pack").unwrap() < text.find("zzzz_whmm_low_detail.pack").unwrap(), "{text}");
    }
    // built by the first launch only, with a card that ends complete
    let progress = fixture.sent("workshopModStagingProgress");
    assert_eq!(progress.iter().filter(|event| event["status"] == "complete").count(), 1, "{progress:?}");
    assert!(progress.iter().any(|event| event["percent"] == 100 && event["status"] == "running"), "{progress:?}");
    assert!(!fixture.backend.shared.app.launch.staging.refuses_launch_for_test(false));

    fixture.launch(fixture.request(mods.clone(), json!({}), None), fixture.env()).await;
    assert!(!list().contains("low_detail"), "{}", list());

    // the mods' assets: copies of the Workshop mod's are listed before every mod, the data mod's stay sharp
    let mod_texture = |folder: &Path, name: &str, entry: &str| {
        let mut texture = vec![0; 128 + (128 * 128 + 64 * 64 + 32 * 32) * 8 / 16];
        texture[..4].copy_from_slice(b"DDS ");
        for (at, value) in [(12, 128u32), (16, 128), (28, 3)] {
            texture[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        texture[84..88].copy_from_slice(b"DXT1");
        let entry = whmm_core::pack_write::PackWriteEntry::buffer(entry, texture, false);
        whmm_core::pack_write::write_raw_pack(folder.join(name).to_str().unwrap(), &[entry], &metadata).unwrap();
    };
    mod_texture(&fixture.content.join("1"), "zzz_mod.pack", "x\\workshop.dds");
    mod_texture(&fixture.data, "data_mod.pack", "x\\data.dds");
    let both = vec![mods[0].clone(), mod_json("data_mod.pack", &fixture.data, true, true)];
    fixture.launch(fixture.request(both.clone(), options.clone(), None), fixture.env()).await;
    let text = list();
    let at = |part: &str| text.find(part).unwrap_or_else(|| panic!("{part}: {text}"));
    let directory = format!("add_working_directory \"{}\";", cache.display());
    assert_eq!(text.matches(&directory).count(), 1, "{text}");
    let low = at("mod \"!!!!whmm_low_detail_mods.pack\";");
    assert!(at(&directory) < low && low < at("data_mod.pack") && low < at("zzz_mod.pack"), "{text}");
    assert!(text.ends_with("\nmod \"zzzz_whmm_low_detail.pack\";"), "{text}");
    let built = whmm_core::pack::PackReader::open(
        &cache.join("!!!!whmm_low_detail_mods.pack").to_string_lossy(),
        whmm_core::pack::PackGame::Wh3,
        whmm_core::pack::DEFAULT_MAX_INDEX_BYTES,
    )
    .unwrap();
    let names: Vec<&str> = built.index().entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, ["x\\workshop.dds"]);
    drop(built);
    // the Workshop mod excluded by name, whatever the case: nothing is left to shrink
    let excluded = json!({ "isLowDetailAssetsEnabled": true, "lowDetailExcludedMods": ["ZZZ_mod.pack"] });
    fixture.launch(fixture.request(both.clone(), excluded, None), fixture.env()).await;
    assert!(!list().contains("low_detail_mods") && list().contains("zzzz_whmm_low_detail.pack"), "{}", list());
    let base_only = json!({ "isLowDetailAssetsEnabled": true, "isLowDetailModAssetsEnabled": false });
    fixture.launch(fixture.request(both, base_only, None), fixture.env()).await;
    assert!(!list().contains("low_detail_mods") && list().contains("zzzz_whmm_low_detail.pack"), "{}", list());

    // an update of the game: without the option the outdated cache goes at the launch
    std::fs::write(fixture.data.join("manifest.txt"), "terrain.pack\nskyboxes.pack\n").unwrap();
    std::fs::write(fixture.data.join("skyboxes.pack"), "not a pack").unwrap();
    fixture.launch(fixture.request(mods.clone(), json!({}), None), fixture.env()).await;
    assert!(!cache.exists());

    // a source that cannot be read: a warning, the launch goes on without the option
    fixture.launch(fixture.request(mods, options, None), fixture.env()).await;
    assert!(!list().contains("low_detail"), "{}", list());
    assert!(!cache.exists());
    assert!(fixture.toasts().iter().any(|toast| toast.starts_with("Couldn't build the low-detail assets")));
}
