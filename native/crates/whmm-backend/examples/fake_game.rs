//! Inert launch target for disposable launch-parity fixtures.
//!
//! It never opens a game process or touches game/user data. It writes one JSON record
//! to `WHMM_FAKE_GAME_RECORD` (if set), then exits with `WHMM_FAKE_GAME_EXIT_CODE`.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process;
use std::thread;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    // Keep a small, bounded working set so process detection can exercise the same
    // minimum-RSS branch as the game without allocating an unbounded fixture.
    let mut touched_memory = vec![0_u8; 16 * 1024 * 1024];
    for (index, byte) in touched_memory.iter_mut().step_by(4096).enumerate() {
        *byte = index as u8;
    }
    let cwd = env::current_dir().ok();
    let mod_list = cwd.as_ref().and_then(|path| {
        ["used_mods.txt", "my_mods.txt"]
            .into_iter()
            .map(|name| path.join(name))
            .find(|path| path.is_file())
    });
    let mod_list_bytes = mod_list.as_ref().and_then(|path| fs::read(path).ok());
    let selected_env: std::collections::BTreeMap<_, _> = ["SteamAppId", "STEAM_COMPAT_DATA_PATH"]
        .into_iter()
        .filter_map(|key| env::var_os(key).map(|value| (key, value.to_string_lossy().into_owned())))
        .collect();
    let record = serde_json::json!({
        "args": args,
        "current_dir": cwd.as_ref().map(|path| path.to_string_lossy().into_owned()),
        "mod_list": mod_list_bytes.as_ref().map(|bytes| {
            serde_json::json!({ "file": mod_list.as_ref().and_then(|path| path.file_name()).map(|name| name.to_string_lossy()), "length": bytes.len(), "bytes": bytes })
        }),
        "selected_env": selected_env,
    });

    if let Some(path) = env::var_os("WHMM_FAKE_GAME_RECORD").map(PathBuf::from) {
        let temporary = path.with_extension("json.tmp");
        let result = fs::write(
            &temporary,
            serde_json::to_vec_pretty(&record).expect("JSON record"),
        )
        .and_then(|()| fs::rename(&temporary, &path));
        if let Err(error) = result {
            eprintln!(
                "fake_game: could not write record {}: {error}",
                path.display()
            );
            process::exit(125);
        }
    }

    if let Some(path) = env::var_os("WHMM_FAKE_GAME_STOP_FILE").map(PathBuf::from) {
        let timeout = env::var("WHMM_FAKE_GAME_WAIT_SECONDS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(30)
            .clamp(1, 30);
        let deadline = Instant::now() + Duration::from_secs(timeout);
        while !path.exists() && Instant::now() < deadline {
            // Read the working set periodically so it remains resident for the process check.
            std::hint::black_box(&touched_memory);
            thread::sleep(Duration::from_millis(50));
        }
    }

    let code = env::var("WHMM_FAKE_GAME_EXIT_CODE")
        .ok()
        .and_then(|value| value.parse::<i32>().ok())
        .unwrap_or(0);
    process::exit(code);
}
