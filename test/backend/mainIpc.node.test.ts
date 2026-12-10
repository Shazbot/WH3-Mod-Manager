import { beforeEach, describe, expect, it, vi } from "vitest";

const handlers = new Map<string, (...args: unknown[]) => unknown>();
const listeners = new Map<string, (...args: unknown[]) => unknown>();
vi.mock("electron", () => ({
  BrowserWindow: { getAllWindows: () => [] },
  ipcMain: {
    removeHandler: (channel: string) => handlers.delete(channel),
    handle: (channel: string, fn: (...args: unknown[]) => unknown) => handlers.set(channel, fn),
    removeAllListeners: (channel: string) => listeners.delete(channel),
    on: (channel: string, fn: (...args: unknown[]) => unknown) => listeners.set(channel, fn),
  },
}));

import { handleBackendCommand, registerBackendIpc } from "../../src/backend/main";
import { resetNativeBindingForTests } from "../../src/native/loader";

const env = process.env;
const assetHostManagerCommands = [
  "asset_host_export_model",
  "asset_host_export_animations",
  "asset_host_export_batch",
  "asset_host_animation_catalog",
  "asset_host_preview_release",
  "asset_host_preview_timing_report",
  "asset_host_preview_read",
  "asset_host_painter_export",
  "asset_host_painter_open",
  "asset_host_painter_save_path_respond",
];
const names = new Set([
  ...assetHostManagerCommands,
  "native_status",
  "launch_write_structured_mod_list",
  "launch_stage_modding_packs",
  "launch_encode_overwrite_rows",
  "launch_overwrite_preflight",
  "launch_overwrite_output",
  "launch_find_game_processes",
  "launch_is_windows_process_running",
  "launch_parse_process_output",
  "launch_start_process",
  "launch_terminate_game_process",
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
  "flows_inspect_onnx_pack",
  "flows_run_launch",
  "flows_invalidate_launch_cache",
  "native_patches_decode_entry",
  "native_patches_inspect_plan",
  "native_patches_protocol_run",
  "native_patches_prepare",
  "native_patches_launch",
  "native_patches_discard",
  "watch_start",
  "native_patches_list_flow_templates",
]);
const target = { command: vi.fn(async () => "{}") };
const code = async (p: Promise<unknown>) => JSON.parse(((await p.catch((e: Error) => e)) as Error).message).code;

beforeEach(() => target.command.mockClear());

describe("backendCommand validation", () => {
  it("rejects unknown names and non-string arguments before reaching Rust", async () => {
    expect(await code(handleBackendCommand(target, names, "nope", "{}", undefined))).toBe("UNKNOWN_COMMAND");
    expect(await code(handleBackendCommand(target, names, 5, "{}", undefined))).toBe("UNKNOWN_COMMAND");
    expect(await code(handleBackendCommand(target, names, "native_status", { a: 1 }, undefined))).toBe("INVALID_ARGS");
    expect(await code(handleBackendCommand(target, names, "native_status", "{}", 7))).toBe("INVALID_ARGS");
    expect(await code(handleBackendCommand(target, names, "native_status", "{}", ""))).toBe("INVALID_ARGS");
    expect(target.command).not.toHaveBeenCalled();
  });

  it("keeps launch mod-list and overwrite commands main-only", async () => {
    for (const name of [
      "launch_write_structured_mod_list",
      "launch_stage_modding_packs",
      "launch_encode_overwrite_rows",
      "launch_overwrite_preflight",
      "launch_overwrite_output",
    ]) {
      expect(await code(handleBackendCommand(target, names, name, "{}", undefined))).toBe("UNKNOWN_COMMAND");
    }
    expect(target.command).not.toHaveBeenCalled();
  });

  it("keeps every launch_* command main-only", async () => {
    // Main-side callers (createMainCommands, launchIoNative) bypass this guard; launchIo.node.test.ts covers them.
    const launchNames = [...names].filter((candidate) => candidate.startsWith("launch_"));
    expect(launchNames).toHaveLength(14);
    for (const name of launchNames) {
      expect(await code(handleBackendCommand(target, names, name, "{}", undefined))).toBe("UNKNOWN_COMMAND");
    }
    expect(target.command).not.toHaveBeenCalled();
  });

  it("keeps Game Log file commands unavailable on the generic renderer transport", async () => {
    expect(await code(handleBackendCommand(target, names, "game_log_read_tail", "{}", undefined))).toBe(
      "UNKNOWN_COMMAND",
    );
    expect(await code(handleBackendCommand(target, names, "game_log_count_errors", "{}", undefined))).toBe(
      "UNKNOWN_COMMAND",
    );
    expect(target.command).not.toHaveBeenCalled();
  });

  it("keeps Steam Workshop subscription file reads main-only", async () => {
    expect(await code(handleBackendCommand(target, names, "steam_workshop_read_subscriptions", "{}", undefined))).toBe(
      "UNKNOWN_COMMAND",
    );
    expect(target.command).not.toHaveBeenCalled();
  });

  it("keeps Steam and GitHub HTTP commands main-only", async () => {
    for (const name of [
      "steam_collection_lookup",
      "steam_legacy_pack_name",
      "github_app_update_check",
      "github_wh3_patch_history",
    ]) {
      expect(await code(handleBackendCommand(target, names, name, "{}", undefined))).toBe("UNKNOWN_COMMAND");
    }
    expect(target.command).not.toHaveBeenCalled();
  });

  it("keeps the Steam sidecar commands main-only", async () => {
    for (const name of ["steam_worker_run", "steam_download_wait_start", "steam_download_wait_add", "asset_host_run"]) {
      expect(await code(handleBackendCommand(target, names, name, "{}", "steam-1"))).toBe("UNKNOWN_COMMAND");
    }
    expect(target.command).not.toHaveBeenCalled();
  });

  it("keeps the WH3AssetHost manager commands main-only", async () => {
    for (const name of assetHostManagerCommands) {
      expect(await code(handleBackendCommand(target, names, name, "{}", undefined))).toBe("UNKNOWN_COMMAND");
    }
    expect(target.command).not.toHaveBeenCalled();
  });

  it("keeps Workshop staging filesystem commands main-only", async () => {
    for (const name of [...names].filter((candidate) => candidate.startsWith("workshop_staging_"))) {
      expect(await code(handleBackendCommand(target, names, name, "{}", undefined))).toBe("UNKNOWN_COMMAND");
    }
    expect(target.command).not.toHaveBeenCalled();
  });

  it("keeps the mod file action commands main-only", async () => {
    for (const name of [...names].filter((candidate) => candidate.startsWith("mod_files_"))) {
      expect(await code(handleBackendCommand(target, names, name, "{}", undefined))).toBe("UNKNOWN_COMMAND");
    }
    expect(target.command).not.toHaveBeenCalled();
  });

  it("keeps the flow engine commands main-only", async () => {
    for (const name of [...names].filter((candidate) => candidate.startsWith("flows_"))) {
      expect(await code(handleBackendCommand(target, names, name, "{}", undefined))).toBe("UNKNOWN_COMMAND");
    }
    expect(target.command).not.toHaveBeenCalled();
  });

  it("keeps the native patch commands main-only", async () => {
    for (const name of [...names].filter((candidate) => candidate.startsWith("native_patches_"))) {
      expect(await code(handleBackendCommand(target, names, name, "{}", undefined))).toBe("UNKNOWN_COMMAND");
    }
    expect(target.command).not.toHaveBeenCalled();
  });

  it("keeps the Visuals session and Unit Viewer helper commands main-only", async () => {
    for (const name of [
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
    ]) {
      const withName = new Set([...names, name]);
      expect(await code(handleBackendCommand(target, withName, name, "{}", undefined))).toBe("UNKNOWN_COMMAND");
    }
    expect(target.command).not.toHaveBeenCalled();
  });

  it("keeps the watcher command main-only", async () => {
    expect(await code(handleBackendCommand(target, names, "watch_start", "{}", "id-1"))).toBe("UNKNOWN_COMMAND");
    expect(target.command).not.toHaveBeenCalled();
  });

  it("forwards valid calls with a null request id when absent", async () => {
    await expect(handleBackendCommand(target, names, "native_status", "{}", undefined)).resolves.toBe("{}");
    await handleBackendCommand(target, names, "native_status", "{}", "id-1");
    expect(target.command.mock.calls).toEqual([
      ["native_status", "{}", null],
      ["native_status", "{}", "id-1"],
    ]);
  });
});

describe("registerBackendIpc", () => {
  it("registers the two channels and rejects with the clear error when the addon is unavailable", async () => {
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    registerBackendIpc();
    registerBackendIpc(); // idempotent
    expect([...handlers.keys()]).toEqual(["backendCommand"]);
    expect([...listeners.keys()]).toEqual(["backendCancel"]);
    await expect(handlers.get("backendCommand")!({}, "native_status", "{}", undefined)).rejects.toThrow(
      /The Rust backend needs the WHMM native addon/,
    );
    expect(() => listeners.get("backendCancel")!({}, "x")).not.toThrow();
    delete env.WHMM_NATIVE;
    resetNativeBindingForTests();
  });
});
