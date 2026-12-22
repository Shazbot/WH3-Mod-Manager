use std::sync::Arc;

use crate::app_control::hub::{AppState, Hub, LaunchOutcome};

fn started() -> LaunchOutcome {
    LaunchOutcome { started: true, message: None }
}

#[test]
fn a_stale_launch_outcome_is_ignored() {
    let hub = Arc::new(Hub::default());
    hub.launch_begin(1);
    assert!(hub.launch_in_progress());
    // The wait gave up (D-AC-LAUNCH-STUCK) and a later launch began: the old reporter must not settle the new one.
    hub.clear_launch();
    assert!(!hub.launch_in_progress());
    hub.launch_begin(2);
    assert!(!hub.launch_outcome(1, started()));
    assert!(hub.launch_in_progress());
    assert!(hub.launch_outcome(2, started()));
    assert!(!hub.launch_in_progress());
    assert!(!hub.launch_outcome(2, started()), "an outcome is reported once");
}

#[test]
fn a_waiter_gets_the_next_outcome_and_unregisters_on_drop() {
    let hub = Arc::new(Hub::default());
    let mut waiter = hub.wait_for_outcome();
    hub.launch_begin(7);
    assert!(hub.launch_outcome(7, LaunchOutcome { started: false, message: Some("no".into()) }));
    assert_eq!(waiter.rx.try_recv().unwrap().message.as_deref(), Some("no"));
    let dropped = hub.wait_for_outcome();
    drop(dropped);
    hub.launch_begin(8);
    assert!(hub.launch_outcome(8, started()));
}

#[test]
fn game_requests_exclude_each_other() {
    let hub = Arc::new(Hub::default());
    let guard = hub.try_acquire().expect("free");
    assert!(hub.try_acquire().is_none());
    assert!(hub.status_launch_in_progress());
    drop(guard);
    assert!(!hub.status_launch_in_progress());
    hub.launch_begin(1);
    assert!(hub.try_acquire().is_none(), "a launch the renderer began also blocks");
}

#[test]
fn one_server_at_a_time() {
    let hub = Arc::new(Hub::default());
    let first = hub.try_serve().expect("first");
    assert!(hub.try_serve().is_none());
    drop(first);
    assert!(hub.try_serve().is_some());
}

#[test]
fn only_the_ready_page_can_reset_the_flag() {
    let hub = Arc::new(Hub::default());
    assert!(!hub.clear_ready(Some(1)), "nothing is ready yet");
    hub.set_ready(1);
    assert!(hub.state().ready);
    assert!(!hub.clear_ready(Some(2)), "another page's reset is ignored");
    assert!(hub.state().ready);
    assert!(hub.clear_ready(Some(1)));
    assert!(!hub.state().ready);
    hub.set_ready(2);
    assert!(hub.clear_ready(None), "no source clears whichever page was ready");
    assert!(!hub.state().ready);
}

#[test]
fn refreshing_the_app_fields_keeps_ready_and_skips_an_unchanged_snapshot() {
    let hub = Arc::new(Hub::default());
    hub.set_ready(1);
    let fields = AppState { app_version: "1".into(), game: "wh3".into(), enabled_mod_count: 3, ..AppState::default() };
    hub.apply_app_fields(fields.clone());
    assert!(hub.state().ready);
    assert_eq!(hub.state().enabled_mod_count, 3);
    hub.apply_app_fields(AppState { enabled_mod_count: 4, ..fields });
    assert!(hub.state().ready);
    assert_eq!(hub.state().enabled_mod_count, 4);
}

#[test]
fn the_snapshot_follows_the_app_state() {
    use whmm_core::json::{Json, JsonObject};
    let backend = crate::backend::Backend::new("test", Arc::new(crate::events::NullSink));
    let root = crate::s24_test_support::TempRoot::new("hub-snapshot");
    backend
        .app()
        .state_init(crate::app::PlatformFacts {
            is_dev: true,
            app_version: "4.5.6".to_owned(),
            user_data_dir: root.join("ud").to_string_lossy().into_owned(),
            exe_dir: String::new(),
            start_args: Vec::new(),
            os_locale: Some("en-US".to_owned()),
            external_hooks: false,
            schema_dir: String::new(),
            asset_url_base: String::new(),
            resources_dir: String::new(),
            app_path: String::new(),
            is_packaged: false,
        })
        .unwrap();
    let hub = backend.shared.app_control.clone();
    let state = hub.state();
    assert_eq!((state.app_version.as_str(), state.game.as_str(), state.process_name.as_str()), ("4.5.6", "wh3", "Warhammer3.exe"));
    assert!(state.control_enabled && !state.is_game_running && state.game_path.is_none() && !state.ready);
    let app = &backend.shared.app;
    app.txn(|tx| {
        let mut paths = JsonObject::new();
        paths.insert("gamePath", Json::from("C:/Games/wh3"));
        let mut all = tx.get("gamesToGameFolderPaths").and_then(Json::as_obj).cloned().unwrap();
        all.insert("wh3", Json::Obj(paths));
        tx.set("gamesToGameFolderPaths", Json::Obj(all));
        tx.set_bool("isAppControlEnabled", false);
    });
    app.set_game_running(true);
    backend.app().set_enabled_mods("[{},{},{}]").unwrap();
    let state = hub.state();
    assert_eq!(state.game_path.as_deref(), Some(std::path::Path::new("C:/Games/wh3")));
    assert!(!state.control_enabled && state.is_game_running);
    assert_eq!(state.enabled_mod_count, 3);
    app.txn(|tx| {
        tx.set("currentGame", Json::from("attila"));
    });
    let state = hub.state();
    assert_eq!((state.game.as_str(), state.process_name.as_str()), ("attila", "Attila.exe"));
    assert!(state.game_path.is_none(), "the other game has no folder set");
}

#[tokio::test]
async fn a_launch_fails_at_once_when_the_shell_cannot_start_the_game() {
    use crate::app_control::core::Core;
    let hub = Arc::new(Hub::default());
    hub.apply_app_fields(AppState { control_enabled: true, game: "wh3".into(), ..AppState::default() });
    hub.set_ready(1);
    let core = Core::new(super::startup::LogEnv { logs: Default::default() }, hub.clone());
    let launch = r#"{"v":1,"id":"l","method":"launch","params":{"restart":true}}"#;
    // Without the flag the launch is forwarded to the renderer; with it the answer is immediate.
    hub.set_launch_unsupported(Some("Launching the game is not available in the Tauri build yet.".to_owned()));
    let answer = core.handle_line(launch).await;
    assert_eq!(
        answer,
        r#"{"v":1,"id":"l","ok":false,"error":{"code":"LAUNCH_FAILED","message":"Launching the game is not available in the Tauri build yet."}}"#
    );
    // Other requests are unaffected, and the gates still come first.
    assert!(core.handle_line(r#"{"v":1,"id":"s","method":"status"}"#).await.contains(r#""ok":true"#));
    hub.clear_ready(None);
    assert!(core.handle_line(launch).await.contains("NOT_READY"));
}
