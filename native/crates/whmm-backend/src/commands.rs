//! Backend commands. Each is a `#[specta::specta] async fn(CommandContext, Args) -> Result<Res, CommandError>`, the
//! shape tauri-specta registers directly. Add new ones to `all_commands` and regenerate the bindings.
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::events::DevTick;
use crate::registry::Command;

#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativeStatusArgs {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativeStatus {
    pub version: String,
    pub platform: String,
    pub arch: String,
    pub rayon_threads: u32,
    pub commands: Vec<String>,
}

/// Addon version, platform and the registered command names.
#[specta::specta]
pub async fn native_status(
    ctx: CommandContext,
    _args: NativeStatusArgs,
) -> Result<NativeStatus, CommandError> {
    let backend = ctx.backend();
    Ok(NativeStatus {
        version: backend.version().to_string(),
        platform: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        rayon_threads: backend.pool().current_num_threads() as u32,
        commands: backend.command_names(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DevTickerArgs {
    pub count: u32,
    pub interval_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DevTickerResult {
    pub ticks: u32,
}

/// Emits `dev_tick` every `intervalMs`, `count` times. Exists to prove events and cancellation.
#[specta::specta]
pub async fn dev_ticker(
    ctx: CommandContext,
    args: DevTickerArgs,
) -> Result<DevTickerResult, CommandError> {
    let mut ticks = 0;
    while ticks < args.count {
        tokio::select! {
            _ = ctx.cancelled() => return Err(CommandError::cancelled()),
            _ = tokio::time::sleep(Duration::from_millis(u64::from(args.interval_ms))) => {}
        }
        ticks += 1;
        ctx.emit(&DevTick {
            request_id: ctx.request_id().map(str::to_string),
            n: ticks,
        });
    }
    Ok(DevTickerResult { ticks })
}

/// Test hook: panics inside the command.
#[cfg(test)]
#[specta::specta]
pub async fn panic_for_test(
    _ctx: CommandContext,
    _args: NativeStatusArgs,
) -> Result<NativeStatus, CommandError> {
    panic!("intentional command panic")
}

pub fn all_commands() -> Vec<Command> {
    let mut commands = collect_commands![native_status, dev_ticker];
    commands.extend(crate::vanilla_cache::commands());
    commands.extend(crate::vanilla_loc_store::commands());
    commands.extend(crate::vanilla_pack_cache::commands());
    commands.extend(crate::vanilla_pack_files_store::commands());
    commands.extend(crate::schema_cache::commands());
    commands.extend(crate::compat::commands());
    commands.extend(crate::search::commands());
    commands.extend(crate::visuals::commands());
    commands.extend(crate::visuals_session::commands());
    commands.extend(crate::skills::commands());
    commands.extend(crate::tech::commands());
    commands.extend(crate::unit_viewer::commands());
    commands.extend(crate::ancillaries::commands());
    commands.extend(crate::buildings::commands());
    commands.extend(crate::esf_map::commands());
    commands.extend(crate::campaign_save::commands());
    commands.extend(crate::mixer_startpos::commands());
    commands.extend(crate::packs::commands());
    commands.extend(crate::pack_search::commands());
    commands.extend(crate::db_clone::commands());
    commands.extend(crate::game_paths::commands());
    commands.extend(crate::game_log_list::commands());
    commands.extend(crate::campaign_load::commands());
    commands.extend(crate::app_control::commands());
    commands.extend(crate::rpfm_tsv::commands());
    commands.extend(crate::pack_import_plan::commands());
    commands.extend(crate::modding_packs::commands());
    commands.extend(crate::config_io::commands());
    commands.extend(crate::mod_scan::commands());
    commands.extend(crate::pack_headers::commands());
    commands.extend(crate::customizable_mods::commands());
    commands.extend(crate::mod_files::commands());
    commands.extend(crate::mod_file_actions::commands());
    commands.extend(crate::launch_packs::commands());
    commands.extend(crate::launch_io::commands());
    commands.extend(crate::asset_editor_ipc::commands());
    commands.extend(crate::shell_open::commands());
    commands.extend(crate::steam_workshop::commands());
    commands.extend(crate::http_lookup::commands());
    commands.extend(crate::steam_worker::commands());
    commands.extend(crate::asset_host_run::commands());
    commands.extend(crate::asset_host_manager::commands());
    commands.extend(crate::workshop_staging::commands());
    commands.extend(crate::pack_compression::commands());
    commands.extend(crate::workshop_optimizer::commands());
    commands.extend(crate::flows::commands());
    commands.extend(crate::native_patches::commands());
    commands.extend(crate::native_patches_protocol::commands());
    commands.extend(crate::watch::commands());
    commands.extend(crate::app::commands::commands());
    commands.extend(crate::app::skills_save::commands());
    commands.extend(crate::app::tech_save::commands());
    commands
}
