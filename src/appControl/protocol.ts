/**
 * Wire format for the local control pipe between the running WHMM app and the CLI/MCP.
 * One JSON object per line in each direction. See docs/HEADLESS.md ("Control the running app").
 * Types and constants only, with no imports: the main window bundle, main and the headless tools
 * all share it. The pipe path is computed in Rust (whmm-platform endpoint.rs).
 */
export const APP_CONTROL_PROTOCOL_VERSION = 1;

export type AppControlMethod = "status" | "listMods" | "listPresets" | "setMods" | "launch" | "stopGame";

/** Which mods to enable. Identifiers match a pack name (with or without .pack), Workshop ID, or unique display name. */
export interface AppControlModSelection {
  preset?: string;
  /** Enable exactly these mods (plus always-enabled mods) and disable the rest. Applied after `preset`. */
  only?: string[];
  enable?: string[];
  disable?: string[];
  /**
   * Enable these mods and load them first, in this order. Clears every other manual load order
   * position, so the remaining enabled mods follow in the automatic order. Applied last.
   */
  order?: string[];
}

export interface AppControlLaunchOptions {
  skipIntroMovies?: boolean;
  scriptLogging?: boolean;
  /** Game optimizations (WH3 only); which ones is the app's setting. */
  optimizeGame?: boolean;
  /** Native script logging; also turns script logging on (WH3 only). */
  nativeLogging?: boolean;
  /** Low-detail test assets (WH3 and Troy). */
  lowDetailAssets?: boolean;
  /** With low-detail assets: shrink the enabled mods' textures and models too (WH3 and Troy). */
  lowDetailModAssets?: boolean;
  /** With low-detail assets: keep what mods in the data folder hold or use at full detail (WH3 and Troy). */
  lowDetailSkipDataMods?: boolean;
  /** With low-detail assets: the mods to keep at full detail, in place of the app's list (WH3 and Troy). */
  lowDetailExcludedMods?: string[];
  /** Load the bundled LuaSocket DLL for this launch (WH3 only). */
  luaSocket?: boolean;
  /** Report how long the new campaign took to load (implies auto-start campaign and script logging). */
  timeCampaignLoad?: boolean;
  autoStartCustomBattle?: boolean;
  autoStartNewCampaign?: boolean;
  makeUnitsGenerals?: boolean;
  closeAppOnPlay?: boolean;
}

export interface AppControlSetModsParams extends AppControlModSelection {
  dryRun?: boolean;
}

export interface AppControlLaunchParams extends AppControlModSelection {
  /** Launch with the selection without saving it to the mod list. */
  temporary?: boolean;
  /** Load the most recent save. */
  continueLastSave?: boolean;
  /** Load this save file name. */
  save?: string;
  options?: AppControlLaunchOptions;
  /** Refuse to launch when the app is set to another game. */
  game?: string;
  /** Stop a running game first instead of refusing; validates the request before stopping it. */
  restart?: boolean;
  /** Seconds to wait for a stopped game to exit (restart only). */
  stopTimeoutSeconds?: number;
  /** Seconds to wait for the campaign load time (timeCampaignLoad only). */
  campaignLoadTimeoutSeconds?: number;
  /** Internal: check the request without launching. Main sends it before stopping a running game. */
  validateOnly?: boolean;
}

export interface AppControlRequest {
  v: number;
  id: string;
  method: AppControlMethod;
  params?: unknown;
}

/** NOT_READY means the app is still starting; clients retry until their start timeout. */
export type AppControlErrorCode =
  | "NOT_READY"
  | "DISABLED"
  | "INVALID_ARGUMENT"
  | "CONFLICT"
  | "VALIDATION"
  | "LAUNCH_FAILED"
  | "STOP_FAILED"
  | "INTERNAL";

export type AppControlResponse =
  | { v: number; id: string; ok: true; result: unknown }
  | { v: number; id: string; ok: false; error: { code: AppControlErrorCode; message: string; details?: unknown } };

export interface AppControlModSummary {
  name: string;
  humanName: string;
  workshopId: string;
  isEnabled: boolean;
  /** Zero-based position in the game's load order; enabled mods only. */
  loadOrder?: number;
  /** The mod has a manual load order position rather than the automatic one. */
  hasManualLoadOrder: boolean;
  source?: string;
  isAlwaysEnabled: boolean;
}

export interface AppControlModsResult {
  game: string;
  enabledCount: number;
  /** Enabled mods in load order. */
  enabledMods: string[];
  mods: AppControlModSummary[];
  presets: string[];
}

export interface AppControlPresetSummary {
  name: string;
  version?: number;
  modCount: number;
  enabledCount: number;
  /** Entries with no installed mod. */
  missingCount: number;
  isLastSelected: boolean;
}

export interface AppControlPresetsResult {
  game: string;
  presets: AppControlPresetSummary[];
}

export interface AppControlPresetMod {
  /** Pack file name. */
  name: string;
  /** Enabled in the preset. */
  isEnabled: boolean;
  isInstalled: boolean;
  /** The preset entry has a manual load order position. */
  hasManualLoadOrder: boolean;
  /** Absolute path of the pack on disk; installed mods only. */
  path?: string;
  humanName?: string;
  workshopId?: string;
  author?: string;
  categories?: string[];
  source?: string;
  isInData?: boolean;
  /** Zero-based position in `enabledMods`; mods that load only. */
  loadOrder?: number;
}

export interface AppControlPresetDetail {
  game: string;
  name: string;
  version?: number;
  isLastSelected: boolean;
  /** Load order if the preset were applied now, including always-enabled mods. */
  enabledMods: string[];
  /** One per preset entry, in preset order. */
  mods: AppControlPresetMod[];
}

export interface AppControlSelectionResult {
  game: string;
  dryRun: boolean;
  /** `loadOrder` is true when mods enabled before and after load in a different relative order. */
  changed: { enabled: string[]; disabled: string[]; loadOrder: boolean };
  /** Enabled mods in load order. */
  enabledMods: string[];
}

export type AppControlCampaignLoad =
  | { measured: true; seconds: number; scriptLog: string }
  | { measured: false; reason: string };

export interface AppControlLaunchResult {
  game: string;
  temporary: boolean;
  enabledMods: string[];
  save?: string;
  started: boolean;
  /** A running game was stopped before this launch. */
  restarted?: boolean;
  campaignLoad?: AppControlCampaignLoad;
}
