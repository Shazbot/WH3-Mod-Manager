//! `app_*` backend commands for the Electron main process (the Tauri shell calls [`super::AppApi`] directly and exposes its
//! own webview commands). Complex payloads travel as JSON text so key order survives (the config is written in it).
use serde::{Deserialize, Serialize};

use super::text_files::app_write_text_files;
use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::registry::Command;

#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppNoArgs {}

/// `sendApiExists`: the start-up facts to the main window, then the game-running poll.
#[specta::specta]
pub async fn app_send_api_exists(
    ctx: CommandContext,
    _args: AppNoArgs,
) -> Result<(), CommandError> {
    ctx.backend().app().send_api_exists()
}

/// `rendererMainMounted`: the main renderer's React tree mounted (diagnostic only).
#[specta::specta]
pub async fn app_renderer_main_mounted(
    ctx: CommandContext,
    _args: AppNoArgs,
) -> Result<(), CommandError> {
    ctx.backend().app().renderer_main_mounted();
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppSinceArgs {
    pub since: f64,
}

/// The `appData` fields that changed after version `since`, as `{ version, changes }` JSON: how a caller that awaited a
/// state-changing command makes sure its mirror has everything the command did.
#[specta::specta]
pub async fn app_changes_since(
    ctx: CommandContext,
    args: AppSinceArgs,
) -> Result<String, CommandError> {
    Ok(ctx.backend().app().changes_since(args.since as u64))
}

/// `readAppConfig`: reads and classifies `config.json`, answers `fromAppConfig`/`failedReadingConfig` and starts the scan.
#[specta::specta]
pub async fn app_read_config(ctx: CommandContext, _args: AppNoArgs) -> Result<(), CommandError> {
    ctx.backend().app().read_config().await;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppGameChangeArgs {
    pub game: String,
    pub payload_json: String,
}

/// `requestGameChange`: saves what the renderer sent, then switches the game.
#[specta::specta]
pub async fn app_request_game_change(
    ctx: CommandContext,
    args: AppGameChangeArgs,
) -> Result<(), CommandError> {
    ctx.backend()
        .app()
        .request_game_change(&args.game, &args.payload_json)
        .await
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppLanguageArgs {
    pub language: String,
}

#[specta::specta]
pub async fn app_request_language_change(
    ctx: CommandContext,
    args: AppLanguageArgs,
) -> Result<(), CommandError> {
    ctx.backend().app().request_language_change(&args.language);
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppEnabledArgs {
    pub enabled: bool,
}

#[specta::specta]
pub async fn app_sync_features_for_modders(
    ctx: CommandContext,
    args: AppEnabledArgs,
) -> Result<(), CommandError> {
    ctx.backend().app().sync_features_for_modders(args.enabled);
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppPrefixArgs {
    pub prefix: String,
}

#[specta::specta]
pub async fn app_sync_modders_prefix(
    ctx: CommandContext,
    args: AppPrefixArgs,
) -> Result<(), CommandError> {
    ctx.backend().app().sync_modders_prefix(&args.prefix);
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppTreeModesArgs {
    pub skill_trees_display_mode: String,
    pub technology_trees_display_mode: String,
}

#[specta::specta]
pub async fn app_sync_tree_display_modes(
    ctx: CommandContext,
    args: AppTreeModesArgs,
) -> Result<(), CommandError> {
    ctx.backend().app().sync_tree_display_modes(
        &args.skill_trees_display_mode,
        &args.technology_trees_display_mode,
    );
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppJsonArgs {
    pub json: String,
}

#[specta::specta]
pub async fn app_set_skills_view_options(
    ctx: CommandContext,
    args: AppJsonArgs,
) -> Result<(), CommandError> {
    ctx.backend().app().set_skills_view_options(&args.json)
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppRecentPackArgs {
    pub pack_path: String,
    pub known_vanilla_names: Vec<String>,
}

/// Puts a pack at the front of the recent packs. Answers whether the list changed.
#[specta::specta]
pub async fn app_add_recent_pack_path(
    ctx: CommandContext,
    args: AppRecentPackArgs,
) -> Result<bool, CommandError> {
    Ok(ctx
        .backend()
        .app()
        .add_recent_pack_path(&args.pack_path, &args.known_vanilla_names))
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppIdsArgs {
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppPathArgs {
    pub path: String,
}

// ---- The file actions on mods (T9e) ----------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppModPathsArgs {
    /// `None`: every listed mod outside data.
    pub paths: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppListedPackArgs {
    pub path: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppCopyToCustomFolderArgs {
    pub destination_path: String,
    pub mod_paths: Vec<String>,
    pub overwrite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppSyncCustomFolderArgs {
    pub custom_source_id: String,
    pub enabled_workshop_mod_names: Vec<String>,
}

#[specta::specta]
pub async fn app_copy_to_data(ctx: CommandContext, args: AppModPathsArgs) -> Result<(), CommandError> {
    ctx.backend().app().copy_to_data(args.paths).await;
    Ok(())
}

#[specta::specta]
pub async fn app_copy_to_data_as_symbolic_link(ctx: CommandContext, args: AppModPathsArgs) -> Result<(), CommandError> {
    ctx.backend().app().copy_to_data_as_symbolic_link(args.paths).await;
    Ok(())
}

#[specta::specta]
pub async fn app_copy_mod_to_data(ctx: CommandContext, args: AppPathArgs) -> Result<(), CommandError> {
    ctx.backend().app().copy_mod_to_data(args.path).await;
    Ok(())
}

#[specta::specta]
pub async fn app_clean_data(ctx: CommandContext, _args: AppNoArgs) -> Result<(), CommandError> {
    ctx.backend().app().clean_data().await;
    Ok(())
}

#[specta::specta]
pub async fn app_clean_symbolic_links_in_data(ctx: CommandContext, _args: AppNoArgs) -> Result<(), CommandError> {
    ctx.backend().app().clean_symbolic_links_in_data().await;
    Ok(())
}

#[specta::specta]
pub async fn app_delete_pack(ctx: CommandContext, args: AppPathArgs) -> Result<(), CommandError> {
    ctx.backend().app().delete_pack(args.path).await;
    Ok(())
}

#[specta::specta]
pub async fn app_fake_update_pack(ctx: CommandContext, args: AppListedPackArgs) -> Result<(), CommandError> {
    ctx.backend().app().back_up_pack(args.path, args.name, true).await;
    Ok(())
}

#[specta::specta]
pub async fn app_make_pack_backup(ctx: CommandContext, args: AppListedPackArgs) -> Result<(), CommandError> {
    ctx.backend().app().back_up_pack(args.path, args.name, false).await;
    Ok(())
}

/// The reply of `copyModsToNewCustomFolder`, JSON.
#[specta::specta]
pub async fn app_copy_mods_to_new_custom_folder(
    ctx: CommandContext,
    args: AppCopyToCustomFolderArgs,
) -> Result<String, CommandError> {
    Ok(ctx
        .backend()
        .app()
        .copy_mods_to_new_custom_folder(args.destination_path, args.mod_paths, args.overwrite)
        .await)
}

/// The reply of `syncWorkshopModsToCustomFolder`, JSON.
#[specta::specta]
pub async fn app_sync_workshop_mods_to_custom_folder(
    ctx: CommandContext,
    args: AppSyncCustomFolderArgs,
) -> Result<String, CommandError> {
    Ok(ctx
        .backend()
        .app()
        .sync_workshop_mods_to_custom_folder(args.custom_source_id, args.enabled_workshop_mod_names)
        .await)
}

/// `getAllMods`: scans the current game; returns once the newest scan has finished.
#[specta::specta]
pub async fn app_scan_mods(ctx: CommandContext, _args: AppNoArgs) -> Result<(), CommandError> {
    ctx.backend().app().scan_mods().await;
    Ok(())
}

/// `getMods`: the current game's mods (JSON array), unfiltered and not published.
#[specta::specta]
pub async fn app_list_mods(ctx: CommandContext, _args: AppNoArgs) -> Result<String, CommandError> {
    ctx.backend().app().list_mods().await
}

/// The mod (JSON) of one pack path, or null when none can be built.
#[specta::specta]
pub async fn app_build_mod(
    ctx: CommandContext,
    args: AppPathArgs,
) -> Result<Option<String>, CommandError> {
    Ok(ctx.backend().app().build_mod(&args.path).await)
}

/// `onNewPackFound` for a pack the app made itself (a new link in the data folder).
#[specta::specta]
pub async fn app_pack_found(ctx: CommandContext, args: AppPathArgs) -> Result<(), CommandError> {
    ctx.backend().app().pack_found(&args.path).await;
    Ok(())
}

/// `onPackDeleted` for a pack the app removed itself (a link in the data folder).
#[specta::specta]
pub async fn app_pack_deleted(ctx: CommandContext, args: AppPathArgs) -> Result<(), CommandError> {
    ctx.backend().app().pack_deleted(&args.path).await;
    Ok(())
}

/// Stops the mod folder watchers (quit).
#[specta::specta]
pub async fn app_close_watchers(ctx: CommandContext, _args: AppNoArgs) -> Result<(), CommandError> {
    ctx.backend().app().close_watchers().await;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppReadModsArgs {
    pub mods: Vec<super::ReadModArg>,
    pub skip_collision_check: bool,
    pub can_use_customizable_cache: bool,
}

/// `readMods`: analyses the packs (`setPacksDataRead`, `setOverwrittenDataPackedFiles`, `setOutdatedPackFiles`) and answers
/// the paths of the mods the TypeScript side still has to read into `appData.packsData`.
#[specta::specta]
pub async fn app_read_mods(
    ctx: CommandContext,
    args: AppReadModsArgs,
) -> Result<Vec<String>, CommandError> {
    Ok(ctx
        .backend()
        .app()
        .read_mods(
            args.mods,
            args.skip_collision_check,
            args.can_use_customizable_cache,
        )
        .await)
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppCustomizableModsArgs {
    pub paths: Vec<String>,
    pub tables: Vec<String>,
}

/// `getCustomizableMods`: answers `setCustomizableMods` when the map changed.
#[specta::specta]
pub async fn app_get_customizable_mods(
    ctx: CommandContext,
    args: AppCustomizableModsArgs,
) -> Result<(), CommandError> {
    ctx.backend()
        .app()
        .get_customizable_mods(args.paths, args.tables)
        .await;
    Ok(())
}

/// `invalidateCachedPackData`, Rust's part: the pack's customizable entry, cache record and analysis go.
#[specta::specta]
pub async fn app_forget_pack(ctx: CommandContext, args: AppPathArgs) -> Result<(), CommandError> {
    ctx.backend().app().forget_pack(&args.path).await;
    Ok(())
}

/// `requestSaves`: answers `savesPopulated` with the saves of the current game.
#[specta::specta]
pub async fn app_request_saves(ctx: CommandContext, _args: AppNoArgs) -> Result<(), CommandError> {
    ctx.backend().app().request_saves().await;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppSaveNameArgs {
    pub save_name: String,
}

/// `getPacksInSave`: answers `packsInSave` with the packs a save lists.
#[specta::specta]
pub async fn app_send_packs_in_save(
    ctx: CommandContext,
    args: AppSaveNameArgs,
) -> Result<(), CommandError> {
    ctx.backend()
        .app()
        .send_packs_in_save(&args.save_name)
        .await;
    Ok(())
}

/// `getListOfPacksInSave`: the packs a save lists.
#[specta::specta]
pub async fn app_packs_in_save(
    ctx: CommandContext,
    args: AppSaveNameArgs,
) -> Result<Vec<String>, CommandError> {
    Ok(ctx.backend().app().packs_in_save(&args.save_name).await)
}

/// `getSavesFolderPath`: the current game's saves folder.
#[specta::specta]
pub async fn app_saves_folder(
    ctx: CommandContext,
    _args: AppNoArgs,
) -> Result<String, CommandError> {
    Ok(ctx.backend().app().saves_folder().await)
}

#[specta::specta]
pub async fn app_set_enabled_mods(
    ctx: CommandContext,
    args: AppJsonArgs,
) -> Result<(), CommandError> {
    ctx.backend().app().set_enabled_mods(&args.json)
}

#[specta::specta]
pub async fn app_set_mod_load_order_rules(
    ctx: CommandContext,
    args: AppJsonArgs,
) -> Result<(), CommandError> {
    ctx.backend().app().set_mod_load_order_rules(&args.json)
}

/// `getAllModData`: asks Steam about the Workshop mods and sends `setModData`.
#[specta::specta]
pub async fn app_fetch_mod_data(ctx: CommandContext, args: AppIdsArgs) -> Result<(), CommandError> {
    ctx.backend().app().fetch_mod_data(args.ids);
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppWorkshopDownloadArgs {
    pub ids: Vec<String>,
    pub wait: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppWorkshopUnsubscribeArgs {
    pub workshop_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppWorkshopRepairRequest {
    pub workshop_id: String,
    pub remote_timestamp_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppWorkshopRepairArgs {
    pub requests: Vec<AppWorkshopRepairRequest>,
}

/// `subscribeToMods` on the Steam sidecar (Tauri); sends `subscribedToMods` when done.
#[specta::specta]
pub async fn app_workshop_subscribe(ctx: CommandContext, args: AppIdsArgs) -> Result<(), CommandError> {
    ctx.backend().app().workshop_subscribe(args.ids);
    Ok(())
}

/// `unsubscribeToMod`.
#[specta::specta]
pub async fn app_workshop_unsubscribe(ctx: CommandContext, args: AppWorkshopUnsubscribeArgs) -> Result<(), CommandError> {
    ctx.backend().app().workshop_unsubscribe(args.workshop_id, args.name);
    Ok(())
}

/// `forceModDownload` and `forceDownloadMods`.
#[specta::specta]
pub async fn app_workshop_download(ctx: CommandContext, args: AppWorkshopDownloadArgs) -> Result<(), CommandError> {
    ctx.backend().app().workshop_download(args.ids, args.wait);
    Ok(())
}

/// `forceResubscribeMods`.
#[specta::specta]
pub async fn app_workshop_force_resubscribe(ctx: CommandContext, args: AppIdsArgs) -> Result<(), CommandError> {
    ctx.backend().app().workshop_force_resubscribe(args.ids);
    Ok(())
}

/// `repairOutdatedWorkshopMods`.
#[specta::specta]
pub async fn app_workshop_repair(ctx: CommandContext, args: AppWorkshopRepairArgs) -> Result<(), CommandError> {
    let requests = args.requests.into_iter().map(|request| (request.workshop_id, request.remote_timestamp_ms)).collect();
    ctx.backend().app().workshop_repair(requests);
    Ok(())
}

/// `cancelWorkshopRepairAndResubscribeMods`.
#[specta::specta]
pub async fn app_workshop_cancel_repair(ctx: CommandContext, args: AppIdsArgs) -> Result<(), CommandError> {
    ctx.backend().app().workshop_cancel_repair(args.ids);
    Ok(())
}

/// `uploadMod` and `updateMod`.
#[specta::specta]
pub async fn app_workshop_publish(ctx: CommandContext, args: super::WorkshopPublish) -> Result<(), CommandError> {
    ctx.backend().app().workshop_publish(args);
    Ok(())
}

/// The mime type of a mod thumbnail the asset protocol may serve, or null for any other path.
#[specta::specta]
pub async fn app_mod_thumbnail_mime(
    ctx: CommandContext,
    args: AppPathArgs,
) -> Result<Option<String>, CommandError> {
    Ok(ctx
        .backend()
        .app()
        .mod_thumbnail_mime(&args.path)
        .map(str::to_owned))
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppFolderArgs {
    pub game: Option<String>,
    pub path: String,
}

/// The state half of `selectContentFolder` (the dialog is the shell's).
#[specta::specta]
pub async fn app_set_content_folder(
    ctx: CommandContext,
    args: AppFolderArgs,
) -> Result<(), CommandError> {
    ctx.backend()
        .app()
        .set_content_folder(args.game.as_deref(), &args.path)
        .await;
    Ok(())
}

/// The state half of `selectWarhammer3Folder` (the dialog is the shell's).
#[specta::specta]
pub async fn app_set_game_folder(
    ctx: CommandContext,
    args: AppFolderArgs,
) -> Result<(), CommandError> {
    ctx.backend()
        .app()
        .set_game_folder(args.game.as_deref(), &args.path)
        .await;
    Ok(())
}

#[specta::specta]
pub async fn app_update_custom_mod_sources(
    ctx: CommandContext,
    args: AppJsonArgs,
) -> Result<String, CommandError> {
    ctx.backend()
        .app()
        .update_custom_mod_sources(&args.json)
        .await
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppValidateFoldersArgs {
    pub game: String,
    pub folders_json: String,
}

/// The first problem with a custom mod folder list, or null.
#[specta::specta]
pub async fn app_validate_custom_mod_folders(
    ctx: CommandContext,
    args: AppValidateFoldersArgs,
) -> Result<Option<String>, CommandError> {
    ctx.backend()
        .app()
        .validate_custom_mod_folders(&args.game, &args.folders_json)
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppAddCustomFolderArgs {
    pub game: String,
    pub id: String,
    pub path: String,
}

/// Adds a custom mod folder after Data once its mods were copied (`copyModsToNewCustomFolder`). Answers the folder paths JSON.
#[specta::specta]
pub async fn app_add_custom_mod_folder(
    ctx: CommandContext,
    args: AppAddCustomFolderArgs,
) -> Result<String, CommandError> {
    Ok(ctx
        .backend()
        .app()
        .add_custom_mod_folder(&args.game, &args.id, &args.path))
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppPathsArgs {
    pub paths: Vec<String>,
}

/// `{ path: isFolder }` JSON.
#[specta::specta]
pub async fn app_custom_mod_folder_statuses(
    ctx: CommandContext,
    args: AppPathsArgs,
) -> Result<String, CommandError> {
    Ok(ctx.backend().app().custom_mod_folder_statuses(&args.paths))
}

#[specta::specta]
pub async fn app_viewer_pack_files(
    ctx: CommandContext,
    args: AppPathArgs,
) -> Result<Vec<String>, CommandError> {
    ctx.backend().app().viewer_pack_files(args.path).await
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ViewerBulkRenameArgs {
    pub path: String,
    pub search_pattern: String,
    pub replace_target: String,
    pub use_regex: bool,
    #[serde(default)]
    pub is_dev: bool,
    #[serde(default)]
    pub path_filter: Option<String>,
}

#[specta::specta]
pub async fn app_viewer_bulk_rename(
    ctx: CommandContext,
    args: ViewerBulkRenameArgs,
) -> Result<String, CommandError> {
    ctx.backend()
        .app()
        .viewer_bulk_rename_text(
            args.path,
            args.search_pattern,
            args.replace_target,
            args.use_regex,
            args.is_dev,
            args.path_filter,
        )
        .await
}

#[specta::specta]
pub async fn app_viewer_ready(
    ctx: CommandContext,
    _args: AppNoArgs,
) -> Result<super::ViewerSessionSnapshot, CommandError> {
    Ok(ctx.backend().app().viewer_ready())
}

#[specta::specta]
pub async fn app_viewer_open_pack(
    ctx: CommandContext,
    args: AppPathArgs,
) -> Result<super::ViewerSessionSnapshot, CommandError> {
    Ok(ctx.backend().app().viewer_open_pack(&args.path))
}

#[specta::specta]
pub async fn app_viewer_close_pack(
    ctx: CommandContext,
    args: AppPathArgs,
) -> Result<super::ViewerSessionSnapshot, CommandError> {
    Ok(ctx.backend().app().viewer_close_pack(&args.path))
}

#[specta::specta]
pub async fn app_viewer_window_closed(
    ctx: CommandContext,
    _args: AppNoArgs,
) -> Result<(), CommandError> {
    ctx.backend().app().viewer_window_closed();
    Ok(())
}

/// `getDataFolder`: the current game's data folder.
#[specta::specta]
pub async fn app_get_data_folder(
    ctx: CommandContext,
    _args: AppNoArgs,
) -> Result<Option<String>, CommandError> {
    Ok(ctx.backend().app().data_folder())
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppGameArgs {
    pub game: String,
}

/// The `steamapps` folder of a game (remembered), or null.
#[specta::specta]
pub async fn app_steam_apps_folder(
    ctx: CommandContext,
    args: AppGameArgs,
) -> Result<Option<String>, CommandError> {
    Ok(ctx.backend().app().steam_apps_folder(&args.game).await)
}

/// `getFolderPaths`: discovers a game's folders from Steam; answers the folder paths JSON.
#[specta::specta]
pub async fn app_discover_game_folders(
    ctx: CommandContext,
    args: AppGameArgs,
) -> Result<String, CommandError> {
    Ok(ctx.backend().app().discover_game_folders(&args.game).await)
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppHookDoneArgs {
    pub id: f64,
    /// What the hook answers with, as JSON text (the hooks that return something).
    pub result: Option<String>,
}

/// TypeScript finished the `app_hook` request `id`.
#[specta::specta]
pub async fn app_hook_done(ctx: CommandContext, args: AppHookDoneArgs) -> Result<(), CommandError> {
    ctx.backend().app().hook_done(args.id as u64, args.result);
    Ok(())
}

/// `flushAppConfigWrites`: waits for the pending config write (quit).
#[specta::specta]
pub async fn app_flush_config_writes(
    ctx: CommandContext,
    _args: AppNoArgs,
) -> Result<(), CommandError> {
    let backend = ctx.backend().clone();
    ctx.backend()
        .spawn_cpu(move || backend.app().flush_config_writes())
        .await
}

/// `getUpdateData`.
#[specta::specta]
pub async fn app_update_check(
    ctx: CommandContext,
    _args: AppNoArgs,
) -> Result<super::AppUpdateData, CommandError> {
    ctx.backend().app().update_check().await
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdatePrepareArgs {
    pub url: String,
}

/// Downloads and stages the update; the caller then asks the user and calls apply or cancel.
#[specta::specta]
pub async fn app_update_prepare(
    ctx: CommandContext,
    args: AppUpdatePrepareArgs,
) -> Result<super::AppUpdatePrepared, CommandError> {
    ctx.backend().app().update_prepare(&args.url).await
}

/// Starts the update helper. The caller exits when this succeeds.
#[specta::specta]
pub async fn app_update_apply(ctx: CommandContext, _args: AppNoArgs) -> Result<(), CommandError> {
    let backend = ctx.backend().clone();
    ctx.backend()
        .spawn_cpu(move || backend.app().update_apply())
        .await?
}

#[specta::specta]
pub async fn app_update_cancel(ctx: CommandContext, _args: AppNoArgs) -> Result<(), CommandError> {
    ctx.backend().app().update_cancel();
    Ok(())
}

// ---- Steam discovery and config reading for the headless tools (CLI/MCP) ---------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamCandidatesArgs {
    pub platform: String,
    pub home: String,
}

/// `getSteamInstallCandidates`: the conventional Steam roots of a platform (`linux`, `darwin`, else none).
#[specta::specta]
pub async fn steam_install_candidates(
    ctx: CommandContext,
    args: SteamCandidatesArgs,
) -> Result<Vec<String>, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            super::folders::steam_install_candidates(
                &args.platform,
                std::path::Path::new(&args.home),
            )
            .into_iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
        })
        .await
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamParseLibraryArgs {
    pub contents: String,
}

/// `parseLibraryFolders`: the library paths of a `libraryfolders.vdf` text (empty when it does not parse).
#[specta::specta]
pub async fn steam_parse_library_folders(
    ctx: CommandContext,
    args: SteamParseLibraryArgs,
) -> Result<Vec<String>, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            whmm_core::game_paths::parse_library_folders(&args.contents).unwrap_or_default()
        })
        .await
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamFindAppArgs {
    pub app_id: String,
    pub steam_install_path: Option<String>,
    pub platform: String,
    pub home: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamAppLocationResult {
    pub steam_install_path: String,
    pub steam_apps_folder: String,
}

/// `findSteamAppLocation`: the Steam library that holds the app's manifest.
#[specta::specta]
pub async fn steam_find_app_location(
    ctx: CommandContext,
    args: SteamFindAppArgs,
) -> Result<Option<SteamAppLocationResult>, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            super::folders::find_steam_app_location(
                &args.app_id,
                args.steam_install_path.as_deref(),
                &args.platform,
                std::path::Path::new(&args.home),
            )
            .map(|found| SteamAppLocationResult {
                steam_install_path: found.steam_install_path,
                steam_apps_folder: found.steam_apps_folder,
            })
        })
        .await
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppConfigFoldersArgs {
    pub config_text: String,
    pub game: String,
}

/// The folders a game has in a stored `config.json` text, migrated like the app does (`{ dataFolder?, contentFolder? }`
/// JSON), or null when the text is not a valid config.
#[specta::specta]
pub async fn app_config_game_folders(
    ctx: CommandContext,
    args: AppConfigFoldersArgs,
) -> Result<Option<String>, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            let parsed = whmm_core::json::Json::parse(&args.config_text).ok()?;
            let migrated = super::config::migrate_app_config(parsed).ok()?;
            let paths = migrated.get("gameFolderPaths")?.get(&args.game)?;
            let mut out = whmm_core::json::JsonObject::new();
            for key in ["dataFolder", "contentFolder"] {
                if let Some(value) = paths.get(key) {
                    out.insert(key, value.clone());
                }
            }
            Some(whmm_core::json::Json::Obj(out).to_json_string())
        })
        .await
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppTestBootArgs {
    pub user_data_dir: String,
    pub fields_json: String,
}

/// Test seam for the Electron integration tests: initialises the state and sets mirrored fields. Refuses unless the
/// process was started with `WHMM_TEST_STATE=1`, so the app never exposes it. Answers the `{ version, changes }` JSON.
#[specta::specta]
pub async fn app_test_boot(
    ctx: CommandContext,
    args: AppTestBootArgs,
) -> Result<String, CommandError> {
    if std::env::var("WHMM_TEST_STATE").as_deref() != Ok("1") {
        return Err(CommandError::invalid_args(
            "app_test_boot is only available with WHMM_TEST_STATE=1",
        ));
    }
    let fields = match whmm_core::json::Json::parse(&args.fields_json) {
        Ok(whmm_core::json::Json::Obj(fields)) => fields,
        _ => return Err(CommandError::invalid_args("the fields must be an object")),
    };
    ctx.backend().app().test_boot(&args.user_data_dir, &fields)
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppDiagnosticPathArgs {
    pub target: String,
}

/// What `app_diagnostic_path` answers: the path, or the text the renderer shows.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppDiagnosticPath {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
}

/// `gameLogList`: the current game's logs and the error counts already known.
#[specta::specta]
pub async fn app_game_log_list(
    ctx: CommandContext,
    _args: AppNoArgs,
) -> Result<super::GameLogListResult, CommandError> {
    Ok(ctx.backend().app().game_log_list().await)
}

#[derive(Debug, Clone, Default, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppGameLogOpenArgs {
    /// Anything but a string is "not a game log".
    #[serde(default, deserialize_with = "lenient_string")]
    #[specta(type = Option<String>)]
    pub path: Option<String>,
}

fn lenient_string<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)?
        .as_str()
        .map(str::to_owned))
}

/// `gameLogOpen`: the log's lines now, `gameLogAppend` after. The newest open wins.
#[specta::specta]
pub async fn app_game_log_open(
    ctx: CommandContext,
    args: AppGameLogOpenArgs,
) -> Result<super::GameLogOpenResult, CommandError> {
    Ok(ctx.backend().app().game_log_open(args.path).await)
}

#[specta::specta]
pub async fn app_game_log_close(
    ctx: CommandContext,
    _args: AppNoArgs,
) -> Result<super::GameLogDone, CommandError> {
    Ok(ctx.backend().app().game_log_close())
}

#[specta::specta]
pub async fn app_game_log_stop_watching(
    ctx: CommandContext,
    _args: AppNoArgs,
) -> Result<super::GameLogDone, CommandError> {
    Ok(ctx.backend().app().game_log_stop_watching())
}

#[specta::specta]
pub async fn app_game_log_search(
    ctx: CommandContext,
    args: super::GameLogSearchArgs,
) -> Result<super::GameLogSearchResult, CommandError> {
    Ok(ctx.backend().app().game_log_search(args).await)
}

/// Stops the open game log and the log list watcher and waits for them (main window closed, quit).
#[specta::specta]
pub async fn app_game_logs_stop(ctx: CommandContext, _args: AppNoArgs) -> Result<(), CommandError> {
    ctx.backend().app().stop_game_logs().await;
    Ok(())
}

/// `openDiagnosticPath` (path half): `appLogFile`, `appLogsFolder` or `latestGameScriptLog`. The shell copies or opens it.
#[specta::specta]
pub async fn app_diagnostic_path(
    ctx: CommandContext,
    args: AppDiagnosticPathArgs,
) -> Result<AppDiagnosticPath, CommandError> {
    Ok(
        match ctx.backend().app().diagnostic_path(&args.target).await {
            Ok(path) => AppDiagnosticPath {
                path: Some(path),
                error: None,
            },
            Err(error) => AppDiagnosticPath {
                path: None,
                error: Some(error),
            },
        },
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppCompareFilesArgs {
    pub first: String,
    pub second: String,
}

/// `compareModsByteForByte`.
#[specta::specta]
pub async fn app_compare_files(
    ctx: CommandContext,
    args: AppCompareFilesArgs,
) -> Result<super::FilesComparison, CommandError> {
    Ok(ctx
        .backend()
        .app()
        .compare_files(&args.first, &args.second)
        .await)
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppManualFlowArgs {
    pub request_json: String,
    pub utc_offset_minutes: f64,
    pub onnx_runtime_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppCompatibilityArgs {
    pub mods: Vec<super::feature::ModArg>,
}

#[specta::specta]
pub async fn app_check_compatibility(
    ctx: CommandContext,
    args: AppCompatibilityArgs,
) -> Result<(), CommandError> {
    ctx.backend().app().check_compatibility(args.mods).await;
    Ok(())
}

#[specta::specta]
pub async fn app_execute_manual_flow(
    ctx: CommandContext,
    args: AppManualFlowArgs,
) -> Result<String, CommandError> {
    ctx.backend()
        .app()
        .execute_manual_flow(
            &args.request_json,
            args.utc_offset_minutes,
            args.onnx_runtime_path,
        )
        .await
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppFlowPackArgs {
    pub request_json: String,
}

#[specta::specta]
pub async fn app_manual_flow_pack(ctx: CommandContext, args: AppFlowPackArgs) -> Result<String, CommandError> {
    ctx.backend().app().manual_flow_pack(&args.request_json).await
}

/// `startGame`: `{ mods, options, saveName?, runId?, senderId?, ... }` in, `{ started, message?, ... }` out. Resolves when the
/// launch has ended (the game started or the launch failed); never rejects for a launch problem.
#[specta::specta]
pub async fn app_start_game(ctx: CommandContext, args: AppFlowPackArgs) -> Result<String, CommandError> {
    ctx.backend().app().start_game(&args.request_json).await
}

/// `cancelWorkshopModStaging`: `{ runId?, senderId?, senderDestroyed? }`.
#[specta::specta]
pub async fn app_cancel_workshop_staging(ctx: CommandContext, args: AppFlowPackArgs) -> Result<(), CommandError> {
    ctx.backend().app().cancel_workshop_staging(&args.request_json);
    Ok(())
}

/// `skipWorkshopModOptimization`: `{ runId?, senderId? }`.
#[specta::specta]
pub async fn app_skip_workshop_optimization(ctx: CommandContext, args: AppFlowPackArgs) -> Result<(), CommandError> {
    ctx.backend().app().skip_workshop_optimization(&args.request_json);
    Ok(())
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopStagingCleanupArgs {
    pub enabled: bool,
    pub game_path: Option<String>,
}

#[specta::specta]
pub async fn app_check_workshop_staging_cleanup(
    ctx: CommandContext,
    args: WorkshopStagingCleanupArgs,
) -> Result<(), CommandError> {
    ctx.backend()
        .app()
        .check_workshop_staging_cleanup_on_startup(args.enabled, args.game_path.as_deref())
        .await
}

#[specta::specta]
pub async fn app_terminate_game(ctx: CommandContext, _args: AppNoArgs) -> Result<(), CommandError> {
    ctx.backend().app().terminate_game().await
}

/// The application is quitting: cancels the game launch in progress (a game that already started is not touched).
#[specta::specta]
pub async fn app_cancel_launch(ctx: CommandContext, _args: AppNoArgs) -> Result<(), CommandError> {
    ctx.backend().cancel_launch();
    Ok(())
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppFlowInspectionArgs {
    pub request_json: String,
    pub onnx_runtime_path: Option<String>,
}

#[specta::specta]
pub async fn app_inspect_manual_flow_onnx(ctx: CommandContext, args: AppFlowInspectionArgs) -> Result<String, CommandError> {
    ctx.backend().app().inspect_manual_flow_onnx(&args.request_json, args.onnx_runtime_path).await
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppDesktopSearchArgs {
    pub request_json: String,
    pub viewer: bool,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
pub struct AppDesktopSearchCancelArgs {
    pub viewer: bool,
}

#[specta::specta]
pub async fn app_run_desktop_search(
    ctx: CommandContext,
    args: AppDesktopSearchArgs,
) -> Result<String, CommandError> {
    Ok(ctx
        .backend()
        .app()
        .run_desktop_search(&args.request_json, args.viewer)
        .await)
}

#[specta::specta]
pub async fn app_cancel_desktop_search(
    ctx: CommandContext,
    args: AppDesktopSearchCancelArgs,
) -> Result<(), CommandError> {
    ctx.backend().app().cancel_desktop_search(args.viewer);
    Ok(())
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppDbCloneArgs {
    /// The renderer-safe DB Clone wire arguments. The app host replaces environment and cache fields from AppState.
    pub args_json: String,
    /// Captured before Electron queues reference-tree work; absent callers capture at command execution.
    #[serde(default)]
    pub capture_json: Option<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppDbCloneCancelArgs {
    pub request_id: String,
}

/// Shared DB Clone host for Electron; injects current schema, catalogue, vanilla index and localization cache.
#[specta::specta]
pub async fn app_db_clone_capture(
    ctx: CommandContext,
    _args: AppNoArgs,
) -> Result<String, CommandError> {
    ctx.backend().app().db_clone_capture_json()
}

#[specta::specta]
pub async fn app_db_clone_tree(
    ctx: CommandContext,
    args: AppDbCloneArgs,
) -> Result<String, CommandError> {
    ctx.backend()
        .app()
        .db_clone_tree_with_capture(&args.args_json, args.capture_json.as_deref())
        .await
}

#[specta::specta]
pub async fn app_db_clone_indirect_refs(
    ctx: CommandContext,
    args: AppDbCloneArgs,
) -> Result<String, CommandError> {
    ctx.backend()
        .app()
        .db_clone_indirect_refs_with_capture(&args.args_json, args.capture_json.as_deref())
        .await
}

#[specta::specta]
pub async fn app_db_clone_execute(
    ctx: CommandContext,
    args: AppDbCloneArgs,
) -> Result<String, CommandError> {
    ctx.backend()
        .app()
        .db_clone_execute_with_capture(
            &args.args_json,
            ctx.request_id(),
            args.capture_json.as_deref(),
            Some(&ctx),
        )
        .await
}

#[specta::specta]
pub async fn app_db_clone_cancel(
    ctx: CommandContext,
    args: AppDbCloneCancelArgs,
) -> Result<(), CommandError> {
    ctx.backend().cancel(&args.request_id);
    Ok(())
}

pub fn commands() -> Vec<Command> {
    let mut commands = collect_commands![
        app_send_api_exists,
        app_renderer_main_mounted,
        app_changes_since,
        app_read_config,
        app_request_game_change,
        app_request_language_change,
        app_sync_features_for_modders,
        app_sync_modders_prefix,
        app_sync_tree_display_modes,
        app_set_skills_view_options,
        app_add_recent_pack_path,
        app_scan_mods,
        app_list_mods,
        app_build_mod,
        app_copy_to_data,
        app_copy_to_data_as_symbolic_link,
        app_copy_mod_to_data,
        app_clean_data,
        app_clean_symbolic_links_in_data,
        app_delete_pack,
        app_fake_update_pack,
        app_make_pack_backup,
        app_copy_mods_to_new_custom_folder,
        app_sync_workshop_mods_to_custom_folder,
        app_pack_found,
        app_pack_deleted,
        app_close_watchers,
        app_read_mods,
        app_get_customizable_mods,
        app_forget_pack,
        app_request_saves,
        app_send_packs_in_save,
        app_packs_in_save,
        app_saves_folder,
        app_set_enabled_mods,
        app_set_mod_load_order_rules,
        app_fetch_mod_data,
        app_workshop_subscribe,
        app_workshop_unsubscribe,
        app_workshop_download,
        app_workshop_force_resubscribe,
        app_workshop_repair,
        app_workshop_cancel_repair,
        app_workshop_publish,
        app_mod_thumbnail_mime,
        app_set_content_folder,
        app_set_game_folder,
        app_update_custom_mod_sources,
        app_validate_custom_mod_folders,
        app_add_custom_mod_folder,
        app_custom_mod_folder_statuses,
        app_get_data_folder,
        app_write_text_files,
        app_execute_manual_flow,
        app_manual_flow_pack,
        app_start_game,
        app_cancel_workshop_staging,
        app_skip_workshop_optimization,
        app_check_workshop_staging_cleanup,
        app_terminate_game,
        app_cancel_launch,
        app_inspect_manual_flow_onnx,
        app_check_compatibility,
        app_run_desktop_search,
        app_cancel_desktop_search,
        app_db_clone_capture,
        app_db_clone_tree,
        app_db_clone_indirect_refs,
        app_db_clone_execute,
        app_db_clone_cancel,
        app_viewer_pack_files,
        app_viewer_bulk_rename,
        app_viewer_ready,
        app_viewer_open_pack,
        app_viewer_close_pack,
        app_viewer_window_closed,
        app_steam_apps_folder,
        app_discover_game_folders,
        app_hook_done,
        app_flush_config_writes,
        app_update_check,
        app_update_prepare,
        app_update_apply,
        app_update_cancel,
        steam_install_candidates,
        steam_parse_library_folders,
        steam_find_app_location,
        app_config_game_folders,
        app_diagnostic_path,
        app_compare_files,
        app_game_log_list,
        app_game_log_open,
        app_game_log_close,
        app_game_log_stop_watching,
        app_game_log_search,
        app_game_logs_stop,
        app_test_boot,
    ];
    commands.extend(super::feature::commands::commands());
    commands.extend(super::compression::commands());
    commands
}
