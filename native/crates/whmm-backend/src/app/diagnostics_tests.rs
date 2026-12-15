//! Tests of the diagnostic paths and the byte comparison.
use std::path::Path;
use std::sync::Arc;

use whmm_core::json::Json;

use super::compare_files_blocking;
use crate::app::state::test_support::*;
use crate::app::state::AppState;

fn state_in(tag: &str) -> (Arc<AppState>, std::path::PathBuf) {
    let dir = temp_dir(tag);
    let state = Arc::new(AppState::new(Arc::new(Recorder::default())));
    state.init_with(facts(&dir), true, true).unwrap();
    (state, dir)
}

fn set_game_path(state: &AppState, game_path: &str) {
    state.txn(|tx| {
        let mut all = tx.get("gamesToGameFolderPaths").and_then(Json::as_obj).cloned().unwrap();
        let mut paths = all.get("wh3").and_then(Json::as_obj).cloned().unwrap();
        paths.insert("gamePath", game_path.into());
        all.insert("wh3", Json::Obj(paths));
        tx.set("gamesToGameFolderPaths", Json::Obj(all));
    });
}

#[test]
fn the_log_targets_are_the_rust_log_file_and_its_folder() {
    let (state, dir) = state_in("diag-log");
    let file = dir.join("logs").join("main.log");
    assert_eq!(state.diagnostic_path_blocking("appLogFile"), Ok(file.to_string_lossy().into_owned()));
    assert_eq!(state.diagnostic_path_blocking("appLogsFolder"), Ok(dir.join("logs").to_string_lossy().into_owned()));
    assert_eq!(state.diagnostic_path_blocking("somethingElse"), Err("Unknown log path target.".to_owned()));
}

#[test]
fn the_script_log_target_has_the_renderers_error_texts() {
    let (state, dir) = state_in("diag-script");
    assert_eq!(state.diagnostic_path_blocking("latestGameScriptLog"), Err("The game folder is not configured.".to_owned()));
    let game = dir.join("game");
    std::fs::create_dir_all(&game).unwrap();
    set_game_path(&state, &game.to_string_lossy());
    assert_eq!(
        state.diagnostic_path_blocking("latestGameScriptLog"),
        Err(format!("No script_log_* files were found in {}.", game.display()))
    );
    std::fs::write(game.join("script_log_01.txt"), "a").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(30));
    std::fs::write(game.join("script_log_02.txt"), "b").unwrap();
    assert_eq!(state.diagnostic_path_blocking("latestGameScriptLog"), Ok(game.join("script_log_02.txt").to_string_lossy().into_owned()));
    let missing = dir.join("missing");
    set_game_path(&state, &missing.to_string_lossy());
    let error = state.diagnostic_path_blocking("latestGameScriptLog").unwrap_err();
    assert!(error.starts_with("ENOENT: no such file or directory, scandir '"), "{error}");
}

#[test]
fn comparison_checks_every_byte_and_reports_errors_like_node() {
    let dir = temp_dir("diag-compare");
    let (a, b) = (dir.join("local.pack"), dir.join("workshop.pack"));
    let mut contents = vec![0x5au8; 1024 * 1024 + 17];
    std::fs::write(&a, &contents).unwrap();
    std::fs::write(&b, &contents).unwrap();
    assert_eq!(compare_files_blocking(&a, &b), Ok(true));
    *contents.last_mut().unwrap() = 0x2a;
    std::fs::write(&b, &contents).unwrap();
    assert_eq!(compare_files_blocking(&a, &b), Ok(false));
    contents[0] = 0x2a;
    *contents.last_mut().unwrap() = 0x5a;
    std::fs::write(&b, &contents).unwrap();
    assert_eq!(compare_files_blocking(&a, &b), Ok(false));
    let mut longer = contents.clone();
    longer.push(0);
    std::fs::write(&b, &longer).unwrap();
    assert_eq!(compare_files_blocking(&a, &b), Ok(false));
    std::fs::write(&a, b"").unwrap();
    std::fs::write(&b, b"").unwrap();
    assert_eq!(compare_files_blocking(&a, &b), Ok(true));
    assert_eq!(compare_files_blocking(&a, &dir), Err("Both comparison paths must be files.".to_owned()));
    let error = compare_files_blocking(&a, Path::new(&dir.join("nope"))).unwrap_err();
    assert!(error.starts_with("ENOENT: no such file or directory, stat '"), "{error}");
}

#[test]
fn writing_a_report_keeps_the_text_and_reports_node_style_errors() {
    let dir = temp_dir("diag-write");
    let file = dir.join("report.json");
    std::fs::write(&file, "old").unwrap();
    let missing = dir.join("no-folder").join("report.json");
    let error = super::write_text_blocking(&missing, "x").unwrap_err();
    assert!(error.starts_with("ENOENT: no such file or directory, open '"), "{error}");
    super::write_text_blocking(&file, "{\"é\":1}").unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), "{\"é\":1}".as_bytes());
}
