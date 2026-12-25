//! Rust-owned reactions to game process transitions.
use std::sync::atomic::{AtomicBool, Ordering};

use crate::backend::Backend;
use crate::workshop_optimizer::background::scheduler::{workshop_optimizer_background_game_running, FlagArgs};

static REPORTED_PRIORITY_REFUSAL: AtomicBool = AtomicBool::new(false);

/// Applies the non-renderer reactions after AppState has emitted its existing running-state event.
pub(crate) async fn running_changed(backend: &Backend, running: bool) {
    let scheduler = backend.standalone_context();
    if let Err(error) = backend
        .run_in(&scheduler, |ctx| workshop_optimizer_background_game_running(ctx, FlagArgs { active: running }))
        .await
    {
        log::warn!(
            "Could not update the optimizer game-running gate: {}",
            error.message
        );
    }

    if running && backend.shared.app.game_priority_enabled() {
        raise_priority(backend).await;
    }

    if !running {
        if let Err(error) = backend
            .app()
            .cleanup_workshop_staging_after_game_exit()
            .await
        {
            log::error!(
                "Workshop staging cleanup after game exit failed: {}",
                error.message
            );
            backend.app().log_write_now("error", &error.message);
            backend
                .shared
                .app
                .report_config_problem(std::slice::from_ref(&error.message));
        }
    }
}

async fn raise_priority(backend: &Backend) {
    let game = backend.shared.app.current_game();
    let Some(process_name) = super::games::process_name(&game) else {
        return;
    };
    let process_name = process_name.to_owned();
    let platform = if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let ids = match backend
        .spawn_cpu({
            let process_name = process_name.clone();
            let platform = platform.to_owned();
            move || crate::launch_io::find_game_process_ids(&process_name, &platform)
        })
        .await
    {
        Ok(Ok(ids)) => ids,
        Ok(Err(error)) => {
            log::warn!(
                "Failed to find the game process for priority adjustment: {}",
                error.message
            );
            return;
        }
        Err(error) => {
            log::warn!(
                "Failed to find the game process for priority adjustment: {}",
                error.message
            );
            return;
        }
    };
    let Some(pid) = ids.first().copied() else {
        return;
    };
    match backend
        .spawn_cpu(move || crate::launch_io::raise_game_priority(pid, platform))
        .await
    {
        Ok(Ok(())) => backend
            .app()
            .log_write_now("info", "Set game process priority to high."),
        Ok(Err(error)) => report_priority_refusal(backend, &error.message),
        Err(error) => report_priority_refusal(backend, &error.message),
    }
}

fn report_priority_refusal(backend: &Backend, detail: &str) {
    if REPORTED_PRIORITY_REFUSAL.swap(true, Ordering::SeqCst) {
        return;
    }
    let message = format!("Could not raise the game's process priority: {detail}");
    log::error!("{message}");
    backend.app().log_write_now("error", &message);
    backend
        .shared
        .app
        .report_config_problem(std::slice::from_ref(&message));
}
