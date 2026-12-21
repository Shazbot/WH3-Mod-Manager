//! The game-running poll (`isGameRuningCheck` of `index.ts`): every two seconds after the previous check finished, look
//! for the current game's process; a change goes through `AppState::set_game_running` (mirror + `setIsWH3Running`).
use std::time::Duration;

use super::games;
use super::state::AppState;
use crate::backend::Backend;
use crate::error::CommandError;

const INTERVAL: Duration = Duration::from_secs(2);

/// One check with an injectable process probe (`process name -> running?`). A game without a known process name counts as not running.
pub(crate) fn check_once(state: &AppState, probe: &dyn Fn(&str) -> Result<bool, CommandError>) -> bool {
    let game = state.current_game();
    let running = match games::process_name(&game) {
        Some(name) => match probe(name) {
            Ok(running) => running,
            Err(error) => {
                log::warn!("Game process check failed: {}", error.message);
                return false;
            }
        },
        None => false,
    };
    state.set_game_running(running)
}

fn find_process(name: &str) -> Result<bool, CommandError> {
    let platform = if cfg!(windows) { "win32" } else if cfg!(target_os = "macos") { "darwin" } else { "linux" };
    crate::launch_io::find_game_processes(name, platform).map(|pids| !pids.is_empty())
}

/// Starts the poll on the current tokio runtime, once per process.
pub(crate) fn start(backend: &Backend) -> Result<(), CommandError> {
    if !backend.shared.app.claim_poll() {
        return Ok(());
    }
    let handle = tokio::runtime::Handle::try_current()
        .map_err(|_| CommandError::internal("The game poll needs an async runtime"))?;
    let backend = backend.clone();
    handle.spawn(async move {
        loop {
            tokio::time::sleep(INTERVAL).await;
            let state = backend.shared.app.clone();
            match backend.spawn_cpu(move || {
                let changed = check_once(&state, &find_process);
                (changed, state.is_game_running())
            }).await {
                Ok((true, running)) => super::game_runtime::running_changed(&backend, running).await,
                Ok(_) => {}
                Err(error) => log::warn!("Game process check could not run: {}", error.message),
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::state::test_support::*;
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn running_flag_follows_the_probe_and_uses_the_current_games_process() {
        let dir = temp_dir("poll");
        let (state, recorder) = state();
        state.init_for_test(&dir, true, true);
        state.send_api_exists().unwrap();
        recorder.0.lock().unwrap().clear();
        let asked = RefCell::new(Vec::new());
        check_once(&state, &|name| {
            asked.borrow_mut().push(name.to_owned());
            Ok(true)
        });
        state.txn(|tx| {
            tx.set("currentGame", "attila".into());
        });
        check_once(&state, &|name| {
            asked.borrow_mut().push(name.to_owned());
            Ok(true)
        });
        assert_eq!(*asked.borrow(), vec!["Warhammer3.exe", "Attila.exe"]);
        let events = recorder.0.lock().unwrap().clone();
        // One change (false -> true); the second check saw no change.
        assert_eq!(events.iter().filter(|e| e.1 == "setIsWH3Running").count(), 1);
        check_once(&state, &|_| Ok(false));
        assert_eq!(recorder.0.lock().unwrap().iter().filter(|e| e.1 == "setIsWH3Running").count(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failing_probe_keeps_the_last_value() {
        let dir = temp_dir("pollfail");
        let (state, _) = state();
        state.init_for_test(&dir, true, true);
        check_once(&state, &|_| Ok(true));
        check_once(&state, &|_| Err(CommandError::internal("tasklist failed")));
        assert_eq!(state.snapshot().changes.get("isWH3Running"), Some(&whmm_core::json::Json::Bool(true)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_unknown_game_counts_as_not_running() {
        let dir = temp_dir("pollunknown");
        let (state, _) = state();
        state.init_for_test(&dir, true, true);
        check_once(&state, &|_| Ok(true));
        state.txn(|tx| {
            tx.set("currentGame", "nonsense".into());
        });
        check_once(&state, &|_| panic!("no process to probe"));
        assert_eq!(state.snapshot().changes.get("isWH3Running"), Some(&whmm_core::json::Json::Bool(false)));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
