//! `app_*` backend commands for the Electron main process (the Tauri shell calls [`super::AppApi`] directly).
use serde::{Deserialize, Serialize};

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::registry::Command;

#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppNoArgs {}

/// `sendApiExists`: the start-up facts to the main window, then the game-running poll.
#[specta::specta]
pub async fn app_send_api_exists(ctx: CommandContext, _args: AppNoArgs) -> Result<(), CommandError> {
    ctx.backend().app().send_api_exists()
}

/// `rendererMainMounted`: the main renderer's React tree mounted (diagnostic only).
#[specta::specta]
pub async fn app_renderer_main_mounted(ctx: CommandContext, _args: AppNoArgs) -> Result<(), CommandError> {
    ctx.backend().app().renderer_main_mounted();
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppSetCurrentGameArgs {
    pub game: String,
}

/// Transitional (removed in 1b, when the game moves into `AppState`): TypeScript tells the game poll which game is current.
#[specta::specta]
pub async fn app_set_current_game(ctx: CommandContext, args: AppSetCurrentGameArgs) -> Result<(), CommandError> {
    ctx.backend().shared.app.set_current_game(&args.game);
    Ok(())
}

pub fn commands() -> Vec<Command> {
    collect_commands![app_send_api_exists, app_renderer_main_mounted, app_set_current_game]
}
