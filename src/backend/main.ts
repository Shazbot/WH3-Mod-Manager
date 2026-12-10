// Electron main process only. Not reachable from any renderer bundle (.dependency-cruiser.renderer.cjs).
import { BrowserWindow, ipcMain } from "electron";
import { createBackendCommands, describeBackend, type Commands } from "./client";
import { createNativeBackend, logToConsole } from "./native";
import type { NativeBackendHandle } from "../native/loader";
import { setCacheHandleBackend } from "./cacheHandles";

const MAX_REQUEST_ID_LENGTH = 200;
/** File paths and cache byte ranges for these commands are validated and supplied by main-process code only. */
const MAIN_ONLY_COMMANDS: ReadonlySet<string> = new Set([
  "launch_write_structured_mod_list",
  "launch_stage_modding_packs",
  "launch_encode_overwrite_rows",
  "launch_overwrite_preflight",
  "launch_overwrite_output",
  "launch_terminate_game_process",
  "launch_find_game_processes",
  "launch_is_windows_process_running",
  "launch_parse_process_output",
  "launch_start_process",
  "launch_write_copy_pack",
  "launch_write_mod_list",
  "launch_write_option_pack",
  "launch_write_steam_appid",
  "game_log_read_tail",
  "game_log_count_errors",
  "steam_workshop_read_subscriptions",
  "legacy_workshop_materialize",
  "steam_collection_lookup",
  "steam_legacy_pack_name",
  "github_app_update_check",
  "github_wh3_patch_history",
  "steam_worker_run",
  "asset_host_run",
  "asset_host_manager_start",
  "asset_host_manager_stop",
  "asset_host_manager_app_exit",
  "asset_host_decision_respond",
  "asset_host_vanilla_cache_respond",
  "asset_host_export_model",
  "asset_host_export_animations",
  "asset_host_export_batch",
  "asset_host_animation_catalog",
  "asset_host_preview_release",
  "asset_host_preview_timing_report",
  "asset_host_preview_read",
  "asset_host_painter_export",
  "asset_host_painter_save_path_respond",
  "asset_host_painter_open",
  "steam_download_wait_start",
  "steam_download_wait_add",
  "workshop_staging_inspect",
  "workshop_staging_list",
  "workshop_staging_read_text",
  "workshop_staging_write_text",
  "workshop_staging_copy",
  "workshop_staging_place_cached",
  "workshop_staging_remove_entry",
  "workshop_staging_create_directory",
  "workshop_staging_cleanup_root",
  "workshop_staging_folder_info",
  "workshop_staging_reclaimable_size",
  "workshop_staging_create_symlink",
  "mod_files_copy",
  "mod_files_copy_many",
  "mod_files_symlink",
  "mod_files_hard_link",
  "mod_files_create_directory",
  "mod_files_stat_kinds",
  "mod_files_replace",
  "mod_files_remove_file",
  "mod_files_free_bytes",
  "flows_execute_graph",
  "flows_covered_node_types",
  "flows_onnx_probe",
  "flows_inspect_onnx_pack",
  "flows_run_launch",
  "flows_invalidate_launch_cache",
  "native_patches_decode_entry",
  "native_patches_inspect_plan",
  "native_patches_protocol_run",
  "native_patches_prepare",
  "native_patches_launch",
  "native_patches_discard",
  "native_patches_list_flow_templates",
  "vanilla_pack_index_ensure",
  "vanilla_db_cache_ensure",
  "vanilla_loc_cache_ensure",
  "vanilla_pack_files_cache_ensure",
  "vanilla_caches_discard_corrupt",
  "pack_headers_scan",
  "pack_headers_invalidate",
  "pack_signature_stat",
  "customizable_mods_scan",
  "customizable_mods_cache_current",
  "customizable_mods_invalidate",
  "watch_start",
  "game_log_tail_start",
  "visuals_session_open",
  "visuals_session_diagnostics",
  "visuals_reset",
  "visuals_search",
  "visuals_resolve",
  "visuals_read_vmd",
  "visuals_vmd_catalog",
  "visuals_extract",
  "visuals_dds_preview",
  "unit_viewer_helper_session_open",
  "unit_viewer_vmd_catalog",
  "unit_viewer_bin_clips",
  "unit_viewer_skeleton_anim",
  "unit_painter_faction_mask_bindings",
  "unit_viewer_asset",
  "unit_viewer_assets_resolve",
]);

let backend: NativeBackendHandle | undefined;
let knownNames: Set<string> | undefined;

export type BackendEventListener = (name: string, payloadJson: string) => void;

const eventListeners = new Set<BackendEventListener>();
/** Events main-process code consumes itself (`getCompatData`'s, `runGlobalSearch`'s and `executeDBDuplication`'s progress); they are not sent to windows. */
const MAIN_ONLY_EVENTS: ReadonlySet<string> = new Set([
  "compat_progress",
  "global_search_progress",
  "global_search_results",
  "db_clone_progress",
  "workshop_staging_copy_progress",
  "flows_launch_progress",
  "native_patches_skipped",
  "native_patches_attempt",
  "vanilla_pack_index_build_progress",
  "vanilla_db_cache_build_progress",
  "vanilla_pack_files_cache_progress",
  "watch_ready",
  "watch_events",
  "watch_error",
  "game_log_tail",
  "asset_host_started",
  "asset_host_line",
  "asset_host_reset",
  "asset_host_pid",
  "asset_host_decision_request",
  "asset_host_decision_cancelled",
  "asset_host_vanilla_cache_request",
  "asset_host_painter_save_path_request",
  "steam_worker_message",
  "steam_worker_protocol_error",
  "steam_download_wait_update",
]);

/** Main-side subscription to every backend event. Returns the unsubscribe function. */
export const subscribeBackendEvents = (listener: BackendEventListener): (() => void) => {
  eventListeners.add(listener);
  return () => {
    eventListeners.delete(listener);
  };
};

/** Strings go to every window unchanged (the renderer parses them) and to the main-side listeners. */
const forwardEvent = (name: string, payloadJson: string) => {
  for (const listener of [...eventListeners]) {
    try {
      listener(name, payloadJson);
    } catch (error) {
      console.error(`Backend event listener failed for ${name}:`, error);
    }
  }
  if (MAIN_ONLY_EVENTS.has(name)) return;
  for (const window of BrowserWindow.getAllWindows()) {
    if (!window.isDestroyed() && !window.webContents.isDestroyed())
      window.webContents.send("backendEvent", name, payloadJson);
  }
};

/** The one backend of this process, created on first use. Throws the clear addon error when it is unavailable. */
export const getMainBackend = (): NativeBackendHandle => {
  if (!backend) {
    backend = createNativeBackend(forwardEvent, logToConsole);
    knownNames = new Set(backend.commandNames());
    setCacheHandleBackend(backend);
  }
  return backend;
};

const invalidArgs = (message: string) => new Error(JSON.stringify({ code: "INVALID_ARGS", message }));

/** Validates the renderer's arguments, then runs the command. Rejects with the `CommandError` JSON as the message. */
export const handleBackendCommand = (
  target: Pick<NativeBackendHandle, "command">,
  names: ReadonlySet<string>,
  name: unknown,
  argsJson: unknown,
  requestId: unknown,
): Promise<string> => {
  if (typeof name !== "string" || !names.has(name) || MAIN_ONLY_COMMANDS.has(name)) {
    return Promise.reject(
      new Error(JSON.stringify({ code: "UNKNOWN_COMMAND", message: `Unknown backend command: ${String(name)}` })),
    );
  }
  if (typeof argsJson !== "string")
    return Promise.reject(invalidArgs("Backend command arguments must be a JSON string"));
  if (requestId !== undefined && requestId !== null) {
    if (typeof requestId !== "string" || requestId.length === 0 || requestId.length > MAX_REQUEST_ID_LENGTH) {
      return Promise.reject(invalidArgs("Backend request id must be a non-empty string of at most 200 characters"));
    }
  }
  return target.command(name, argsJson, requestId ?? null);
};

/** Registers `backendCommand` (invoke) and `backendCancel` (send). The backend itself is created lazily. */
export const registerBackendIpc = () => {
  ipcMain.removeHandler("backendCommand");
  ipcMain.handle("backendCommand", async (_event, name: unknown, argsJson: unknown, requestId: unknown) => {
    const target = getMainBackend();
    return handleBackendCommand(target, knownNames ?? new Set(), name, argsJson, requestId);
  });
  ipcMain.removeAllListeners("backendCancel");
  ipcMain.on("backendCancel", (_event, requestId: unknown) => {
    if (typeof requestId !== "string" || requestId.length > MAX_REQUEST_ID_LENGTH) return;
    try {
      getMainBackend().cancel(requestId);
    } catch {
      // No addon: nothing is running.
    }
  });
};

/** Typed commands for main-process code, over the same backend. */
export const createMainCommands = (): Commands =>
  createBackendCommands(async (name, argsJson, requestId) =>
    getMainBackend().command(name, argsJson, requestId ?? null),
  );

/** `backend: ok (<n> commands)` or the error; for the startup smoke log. */
export const describeMainBackend = (): Promise<string> => describeBackend(createMainCommands());
