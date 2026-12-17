/**
 * The Tauri build's `window.api`. Pure logic (no `@tauri-apps` imports) so Vitest can drive it; `tauriShim.ts`
 * supplies the real Tauri calls.
 *
 * Every member listed in `apiMembers.ts` gets a placeholder by kind. Ported members are listed in `implemented`
 * and win over the table. Callbacks that Electron calls with an `IpcRendererEvent` first must receive
 * `placeholderIpcEvent` there, so the renderer code stays unchanged.
 */
import { API_MEMBER_KINDS, type ApiMemberKind } from "./apiMembers";
import type { WhmmApi, WhmmApiMember } from "./apiContract";
import debounce from "just-debounce-it";
import { serializeModNames, serializeSharedModList } from "../sharedModList";
import { toSortedModArgs } from "../featureModArgs";
import { toBuildingsPendingRows, toAncillariesPendingRows } from "../featurePendingRows";
import type { BuildingsRegionQuery } from "../buildingsData/types";
import type { BuildingsEditState } from "../buildingsData/edits";
import type { AncillariesEditState } from "../ancillariesData/edits";
import { campaignEditsToJson } from "../esfMap/campaignEdits";
import type { CampaignSaveEdits } from "../esfMap/campaignSaveTypes";
import type { commands as generatedCommands } from "./tauriBindings";
import type { ModArg } from "../backend/bindings";
import type { GameLogListResult, GameLogOpenResult, GameLogSearchResult } from "../gameLogIpc";

/** Stands in for the `IpcRendererEvent` first argument of Electron callbacks (renderers never read it). */
export const placeholderIpcEvent = Object.freeze({}) as never;

export const unavailableMessage = (name: string): string => `${name} is not available in the Tauri build yet`;

export interface TauriApiDeps {
  /** Subscribes to every `backend_event`; returns the unsubscribe function. */
  subscribeBackendEvents: (callback: (name: string, payloadJson: string) => void) => () => void;
  /**
   * Subscribes to one legacy window channel (`setIsDev`...) Rust sends with `emit_to`; the callback gets the payload.
   * Returns the unsubscribe function. Registration is asynchronous in Tauri: `listenersReady` settles it.
   */
  listenChannel?: (channel: string, callback: (payload: unknown) => void) => () => void;
  /** Resolves once every `listenChannel` registration made so far (and any made while waiting) has completed. */
  listenersReady?: () => Promise<void>;
  /** The ported shell commands. */
  commands?: TauriAppCommands;
  /** Reports a failure of a fire-and-forget call. */
  onError?: (message: string) => void;
  /** Called the first time a member that is not ported is used (also for `invoke`s, every time they reject). */
  onUnavailable?: (name: string, kind: ApiMemberKind) => void;
  warn?: (message: string) => void;
}

type ReadModPayload = NonNullable<Parameters<WhmmApi["readMods"]>[0]>;

/** Members the Tauri build really implements (the rest stay placeholders). */
export type ImplementedMembers = Partial<{ [K in WhmmApiMember]: WhmmApi[K] }>;

/**
 * Event members (`ipcRenderer.on` in Electron) the Tauri build delivers from Rust through `emit_to`, with the channel each
 * listens on (the preload names a few differently: `onSkillsViewOptions` listens on `setSkillsViewOptions`).
 */
export const WINDOW_CHANNEL_MEMBERS = {
  handleLog: "handleLog",
  setIsDev: "setIsDev",
  setIsAdmin: "setIsAdmin",
  setCanCreateSymbolicLinks: "setCanCreateSymbolicLinks",
  setIsWH3Running: "setIsWH3Running",
  setStartArgs: "setStartArgs",
  onSkillsViewOptions: "setSkillsViewOptions",
  fromAppConfig: "fromAppConfig",
  failedReadingConfig: "failedReadingConfig",
  modsPopulated: "modsPopulated",
  addMod: "addMod",
  removeMod: "removeMod",
  setPackHeaderData: "setPackHeaderData",
  setModLoadOrderRules: "setModLoadOrderRules",
  setDataModLastChangedLocal: "setDataModLastChangedLocal",
  importModsFromUsedMods: "importModsFromUsedMods",
  addToast: "addToast",
  setAppFolderPaths: "setAppFolderPaths",
  requestGameFolderPaths: "requestGameFolderPaths",
  setContentFolder: "setContentFolder",
  setWarhammer3Folder: "setWarhammer3Folder",
  setCurrentLanguage: "setCurrentLanguage",
  setCurrentGame: "setCurrentGame",
  setIsFeaturesForModdersEnabled: "setIsFeaturesForModdersEnabled",
  setModdersPrefix: "setModdersPrefix",
  setRecentPackPaths: "setRecentPackPaths",
  savesPopulated: "savesPopulated",
  packsInSave: "packsInSave",
  setCustomizableMods: "setCustomizableMods",
  setPacksDataRead: "setPacksDataRead",
  setOverwrittenDataPackedFiles: "setOverwrittenDataPackedFiles",
  setOutdatedPackFiles: "setOutdatedPackFiles",
  setCurrentlyReadingMod: "setCurrentlyReadingMod",
  setLastModThatWasRead: "setLastModThatWasRead",
  // The CLI/MCP control pipe forwards its mod and launch requests here (T2c).
  onAppControlRequest: "appControlRequest",
} as const satisfies Partial<Record<WhmmApiMember, string>>;

/** The Rust commands the Tauri build calls for the ported members (`tauriBindings.ts` has them all). */
export interface TauriAppCommands extends Pick<
  typeof generatedCommands,
  | "appGetBuildingsCatalog"
  | "appGetBuildingsRegionView"
  | "appGetBuildingsCaiRows"
  | "appGetAncillariesCatalog"
  | "appGetAncillariesDetail"
  | "appGetEsfMap"
  | "appExportRegionOwnership"
  | "appImportRegionOwnership"
  | "appExportCampaignSave"
> {
  appSendApiExists(): Promise<unknown>;
  appOpenPath(path: string, reveal: boolean): Promise<unknown>;
  appCopyText(text: string): Promise<unknown>;
  appSelectDirectory(defaultPath: string | null): Promise<string | null>;
  appSelectImportFiles(): Promise<string[]>;
  appSelectImportFolders(): Promise<string[]>;
  appSelectFlowPackFile(): Promise<string | null>;
  appSelectFlowPackSavePath(suggestedName: string | null): Promise<string | null>;
  appExportCompatReport(
    reportText: string,
    suggestedName: string,
  ): Promise<{ success: boolean; savedPath?: string; canceled?: boolean; error?: string }>;
  appOpenDiagnosticPath(target: string, copyPath: boolean): Promise<DiagnosticPathResult>;
  appOpenInSteam(url: string): Promise<unknown>;
  appCompareFiles(first: string, second: string): Promise<{ success: boolean; identical?: boolean; error?: string }>;
  appReadConfig(): Promise<unknown>;
  appSaveConfig(payloadJson: string): Promise<unknown>;
  appRequestGameChange(game: string, payloadJson: string): Promise<unknown>;
  appRequestLanguageChange(language: string): Promise<unknown>;
  appSyncFeaturesForModders(enabled: boolean): Promise<unknown>;
  appSyncModdersPrefix(prefix: string): Promise<unknown>;
  appSyncTreeDisplayModes(skills: string, technology: string): Promise<unknown>;
  appSetSkillsViewOptions(json: string): Promise<unknown>;
  appGetDataFolder(): Promise<string | null>;
  appReadMods(mods: ReadModPayload, skipCollisionCheck: boolean, canUseCustomizableCache: boolean): Promise<string[]>;
  appGetCustomizableMods(paths: string[], tables: string[]): Promise<unknown>;
  appRequestSaves(): Promise<unknown>;
  appGetPacksInSave(saveName: string): Promise<unknown>;
  appGetListOfPacksInSave(saveName: string): Promise<string[]>;
  appCustomModFolderStatuses(paths: string[]): Promise<string>;
  appUpdateCustomModSources(json: string): Promise<string>;
  appSelectContentFolder(game: string | null): Promise<unknown>;
  appSelectGameFolder(game: string | null): Promise<unknown>;
  // Their answers are the `Game Log*Result` shapes of `gameLogIpc.ts`; the generated types read the u64 sizes as `number | null`.
  appGameLogList(): Promise<unknown>;
  appGameLogOpen(path: string | null): Promise<unknown>;
  appGameLogClose(): Promise<unknown>;
  appGameLogStopWatching(): Promise<unknown>;
  appGameLogSearch(request: { query?: string | null; isRegex?: boolean | null; caseSensitive?: boolean | null }): Promise<unknown>;
  appControlReady(): Promise<unknown>;
  appControlResponse(responseJson: string): Promise<unknown>;
  // The Unit Viewer and Visuals (T3c): each answers the final JSON text of its member.
  appGetVisualsUnitsData(mods: ModArg[]): Promise<string>;
  appGetVisualsUnitParts(mods: ModArg[]): Promise<string>;
  appGetUnitViewerCatalog(mods: ModArg[]): Promise<string>;
  appGetUnitViewerDetails(sessionId: string, unitKey: string): Promise<string>;
  appGetUnitViewerAnimationBinClips(sessionId: string, tableName: string, profile: string | null): Promise<string>;
  appGetUnitViewerSkeletonAnim(sessionId: string, assetPath: string): Promise<string>;
  appGetUnitViewerVariantMeshCatalog(sessionId: string, assetPath: string): Promise<string>;
  appGetVisualsVariantMeshCatalog(sessionId: string, assetPath: string): Promise<string>;
  appPrewarmUnitViewerAssets(sessionId: string, assetPaths: string[]): Promise<string>;
  appReadVariantMeshDefinition(sessionId: string, fileName: string): Promise<string>;
  appSearchVisualsFiles(sessionId: string, query: string, offset: number | null, limit: number | null): Promise<string>;
  appOpenInAssetEditor(sessionId: string, packInternalPath: string, mode: string, preferredPackPath: string | null): Promise<string>;
  appExtractVisualsFilesToDirectory(args: {
    sessionId: string;
    outputDirectory: string;
    filePaths: string[];
    preserveFolders: boolean | null;
    preferredPackPath: string | null;
    excludeCommonTextures: boolean | null;
    recursive: boolean | null;
  }): Promise<string>;
}

/** A stand-in for the `ipcRenderer` that Electron's `on` members return. */
const ipcRendererStub = new Proxy(
  {},
  {
    get: () => () => ipcRendererStub,
  },
);

export function createTauriApi(deps: TauriApiDeps, extra: ImplementedMembers = {}): WhmmApi {
  const warned = new Set<string>();
  const warn = deps.warn ?? ((message: string) => console.warn(message));
  const noteUnavailable = (name: string, kind: ApiMemberKind) => deps.onUnavailable?.(name, kind);

  const placeholder = (name: string, kind: ApiMemberKind): unknown => {
    switch (kind) {
      case "invoke":
        return () => {
          noteUnavailable(name, kind);
          return Promise.reject(new Error(unavailableMessage(name)));
        };
      case "send":
      case "custom":
        return () => {
          noteUnavailable(name, kind);
          if (!warned.has(name)) {
            warned.add(name);
            warn(unavailableMessage(name));
          }
          return kind === "custom" ? "" : undefined;
        };
      case "on":
        return () => {
          noteUnavailable(name, kind);
          return ipcRendererStub;
        };
      case "subscribe":
        return () => {
          noteUnavailable(name, kind);
          return () => {};
        };
    }
  };

  const api: Record<string, unknown> = {};
  for (const [name, kind] of Object.entries(API_MEMBER_KINDS) as [WhmmApiMember, ApiMemberKind][]) {
    api[name] = placeholder(name, kind);
  }

  const channelMembers: Record<string, unknown> = {};
  for (const [member, channel] of Object.entries(WINDOW_CHANNEL_MEMBERS)) {
    channelMembers[member] = (callback: (event: never, payload: unknown) => void) => {
      if (deps.listenChannel) deps.listenChannel(channel, (payload) => callback(placeholderIpcEvent, payload));
      else noteUnavailable(member, "on");
      return ipcRendererStub;
    };
  }

  // Tauri registers listeners asynchronously, but the renderer registered its own synchronously: nothing may be sent
  // to Rust before every registration finished, or the first events would be lost. The two start-up sends also run in
  // order (`sendApiExists` makes Rust start sending to the main window; `readAppConfig` answers through it).
  let startup: Promise<unknown> = Promise.resolve();
  const afterListeners = (name: string, call: (commands: TauriAppCommands) => Promise<unknown>) => {
    const { commands, listenersReady } = deps;
    if (!commands) {
      noteUnavailable(name, "send");
      return;
    }
    startup = startup
      .then(() => listenersReady?.())
      .then(() => call(commands))
      .catch((error) => deps.onError?.(`${name}: ${String(error)}`));
  };
  /** Fire and forget, like `ipcRenderer.send`. */
  const send =
    <A extends unknown[]>(name: string, call: (commands: TauriAppCommands, ...args: A) => Promise<unknown>) =>
    (...args: A) => {
      const { commands } = deps;
      if (!commands) {
        noteUnavailable(name, "send");
        return;
      }
      call(commands, ...args).catch((error) => deps.onError?.(`${name}: ${String(error)}`));
    };
  const invoke =
    <A extends unknown[], R>(name: string, call: (commands: TauriAppCommands, ...args: A) => Promise<R>) =>
    (...args: A): Promise<R> => {
      const { commands } = deps;
      if (!commands) {
        noteUnavailable(name, "invoke");
        return Promise.reject(new Error(unavailableMessage(name)));
      }
      return call(commands, ...args);
    };
  /** The text answer of a member, parsed; a command that rejects answers `{ success: false, error }` as the Electron handlers do. */
  const parseMember = async (call: () => Promise<string>): Promise<never> => {
    try {
      return JSON.parse(await call()) as never;
    } catch (error) {
      return logFailure(error) as never;
    }
  };
  const logFailure = (error: unknown) => ({ success: false, error: error instanceof Error ? error.message : String(error) });
  /** A subscription member over a legacy window channel; the remover is the one `ipcRenderer.removeListener` gave. */
  const subscribeChannel = (member: string, channel: string, callback: (payload: unknown) => void) => {
    if (!deps.listenChannel) {
      noteUnavailable(member, "subscribe");
      return () => ipcRendererStub as never;
    }
    const off = deps.listenChannel(channel, callback);
    return () => {
      off();
      return ipcRendererStub as never;
    };
  };
  /** What the renderer's `ConfigSavePayload` sends Rust: the settings and the mod lists it keeps as `allMods`/`enabledMods`. */
  const settingsJson = (payload: ConfigSavePayload) =>
    JSON.stringify({ currentGame: payload.currentGame, config: payload.config, mods: payload.mods });

  const implemented: ImplementedMembers = {
    ...(channelMembers as ImplementedMembers),
    sendApiExists: () => afterListeners("sendApiExists", (commands) => commands.appSendApiExists()),
    readAppConfig: () => afterListeners("readAppConfig", (commands) => commands.appReadConfig()),
    saveConfig: send("saveConfig", (commands, payload: ConfigSavePayload) =>
      commands.appSaveConfig(settingsJson(payload)),
    ),
    requestGameChange: send("requestGameChange", (commands, game: string, payload: ConfigSavePayload) =>
      commands.appRequestGameChange(game, settingsJson(payload)),
    ),
    requestLanguageChange: send("requestLanguageChange", (commands, language: string) =>
      commands.appRequestLanguageChange(language),
    ),
    selectContentFolder: send("selectContentFolder", (commands, game: string | undefined) =>
      commands.appSelectContentFolder(game ?? null),
    ),
    selectWarhammer3Folder: send("selectWarhammer3Folder", (commands, game: string | undefined) =>
      commands.appSelectGameFolder(game ?? null),
    ),
    syncIsFeaturesForModdersEnabled: send("syncIsFeaturesForModdersEnabled", (commands, enabled: boolean) =>
      commands.appSyncFeaturesForModders(enabled),
    ),
    syncModdersPrefix: send("syncModdersPrefix", (commands, prefix: string) => commands.appSyncModdersPrefix(prefix)),
    syncTreeDisplayModes: send(
      "syncTreeDisplayModes",
      (commands, modes: { skillTreesDisplayMode: string; technologyTreesDisplayMode: string }) =>
        commands.appSyncTreeDisplayModes(modes.skillTreesDisplayMode, modes.technologyTreesDisplayMode),
    ),
    setSkillsViewOptions: send("setSkillsViewOptions", (commands, options: SkillsViewOptions) =>
      commands.appSetSkillsViewOptions(JSON.stringify(options)),
    ),
    openFolderInExplorer: send("openFolderInExplorer", (commands, path: string) => commands.appOpenPath(path, true)),
    openDirectoryInExplorer: send("openDirectoryInExplorer", (commands, path: string) => commands.appOpenPath(path, false)),
    openPack: send("openPack", (commands, path: string) => commands.appOpenPath(path, false)),
    putPathInClipboard: send("putPathInClipboard", (commands, path: string) => commands.appCopyText(path)),
    exportModsToClipboard: send("exportModsToClipboard", (commands, mods: Mod[], availableMods: Mod[]) =>
      commands.appCopyText(serializeSharedModList(mods, availableMods)),
    ),
    exportModNamesToClipboard: send("exportModNamesToClipboard", (commands, mods: Mod[]) =>
      commands.appCopyText(serializeModNames(mods)),
    ),
    openInSteam: send("openInSteam", (commands, url: string) => commands.appOpenInSteam(url)),
    openDiagnosticPath: invoke("openDiagnosticPath", (commands, target: DiagnosticPathTarget, copyPath: boolean) =>
      commands.appOpenDiagnosticPath(target, copyPath),
    ),
    compareModsByteForByte: invoke("compareModsByteForByte", (commands, first: string, second: string) =>
      commands.appCompareFiles(first, second),
    ),
    selectDirectory: invoke("selectDirectory", async (commands, defaultPath?: string) =>
      (await commands.appSelectDirectory(defaultPath ?? null)) ?? undefined,
    ),
    selectImportFiles: invoke("selectImportFiles", (commands) => commands.appSelectImportFiles()),
    selectImportFolders: invoke("selectImportFolders", (commands) => commands.appSelectImportFolders()),
    selectFlowPackFile: invoke("selectFlowPackFile", async (commands) => (await commands.appSelectFlowPackFile()) ?? undefined),
    selectFlowPackSavePath: invoke("selectFlowPackSavePath", async (commands, suggestedName?: string) =>
      (await commands.appSelectFlowPackSavePath(suggestedName ?? null)) ?? undefined,
    ),
    exportCompatReport: invoke("exportCompatReport", (commands, reportText: string, suggestedName: string) =>
      commands.appExportCompatReport(reportText, suggestedName),
    ),
    getPathForFile: () => "",
    getDataFolder: invoke("getDataFolder", async (commands) => (await commands.appGetDataFolder()) ?? undefined),
    readMods: debounce(send(
      "readMods",
      (commands, mods: ReadModPayload, skipCollisionCheck: boolean = true, canUseCustomizableCache: boolean = true) =>
        commands.appReadMods(mods, skipCollisionCheck, canUseCustomizableCache),
    ), 100),
    getCustomizableMods: debounce(send(
      "getCustomizableMods",
      (commands, paths: string[], tables: string[]) => commands.appGetCustomizableMods(paths, tables),
    ), 100),
    requestSaves: send("requestSaves", (commands) => commands.appRequestSaves()),
    getPacksInSave: send("getPacksInSave", (commands, saveName: string) => commands.appGetPacksInSave(saveName)),
    getListOfPacksInSave: invoke("getListOfPacksInSave", (commands, saveName: string) =>
      commands.appGetListOfPacksInSave(saveName),
    ),
    getCustomModFolderStatuses: invoke("getCustomModFolderStatuses", async (commands, paths: string[]) =>
      JSON.parse(await commands.appCustomModFolderStatuses(paths)),
    ),
    updateCustomModSources: invoke("updateCustomModSources", async (commands, data: unknown) =>
      JSON.parse(await commands.appUpdateCustomModSources(JSON.stringify(data))),
    ),
    // The game logs (T2b). Like the Electron adapter, a failing call answers `{ success: false, error }`.
    gameLogList: invoke("gameLogList", (commands) => commands.appGameLogList().catch(logFailure) as Promise<GameLogListResult>),
    gameLogOpen: invoke(
      "gameLogOpen",
      (commands, path: string) =>
        commands.appGameLogOpen(typeof path === "string" ? path : null).catch(logFailure) as Promise<GameLogOpenResult>,
    ),
    gameLogClose: invoke("gameLogClose", (commands) => commands.appGameLogClose().catch(logFailure) as Promise<{ success: boolean }>),
    gameLogStopWatching: invoke(
      "gameLogStopWatching",
      (commands) => commands.appGameLogStopWatching().catch(logFailure) as Promise<{ success: boolean }>,
    ),
    gameLogSearch: invoke(
      "gameLogSearch",
      (commands, request: { query: string; isRegex: boolean; caseSensitive: boolean }) =>
        commands.appGameLogSearch(request && typeof request === "object" ? request : {}).catch(logFailure) as Promise<GameLogSearchResult>,
    ),
    // The vanilla cache build card (T3a): Rust sends the same `vanillaDbCacheBuildProgress` object Electron's main did.
    onVanillaDbCacheBuildProgress: (callback: Parameters<WhmmApi["onVanillaDbCacheBuildProgress"]>[0]) =>
      subscribeChannel("onVanillaDbCacheBuildProgress", "vanillaDbCacheBuildProgress", (payload) =>
        callback(placeholderIpcEvent, payload as VanillaDbCacheBuildProgress),
      ),
    onGameLogAppend: (callback: (payload: { path: string; lines: string[]; isReset: boolean }) => void) =>
      subscribeChannel("onGameLogAppend", "gameLogAppend", (payload) =>
        callback(payload as { path: string; lines: string[]; isReset: boolean }),
      ),
    onGameLogErrorCounts: (callback: (counts: Record<string, number>) => void) =>
      subscribeChannel("onGameLogErrorCounts", "gameLogErrorCounts", (payload) =>
        callback(payload as Record<string, number>),
      ),
    onGameLogListChanged: (callback: () => void) =>
      subscribeChannel("onGameLogListChanged", "gameLogListChanged", () => callback()),
    // The app control pipe (T2c): requests arrive on `appControlRequest`, the answer goes back as the JSON text the
    // renderer built (Rust matches it by id and keeps the member order).
    sendAppControlResponse: send("sendAppControlResponse", (commands, response: unknown) =>
      commands.appControlResponse(JSON.stringify(response ?? null)),
    ),
    sendAppControlReady: send("sendAppControlReady", (commands) => commands.appControlReady()),
    // The Unit Viewer and Visuals (T3c). Mods are sorted here (the load order rules are TypeScript's until T6); every answer is
    // the member's JSON text, parsed here; a command that rejects answers the failure shape the Electron adapters do.
    getVisualsUnitsData: invoke("getVisualsUnitsData", (commands, mods: Mod[]) =>
      parseMember(() => commands.appGetVisualsUnitsData(toSortedModArgs(mods))),
    ),
    getVisualsUnitParts: invoke("getVisualsUnitParts", (commands, mods: Mod[]) =>
      parseMember(() => commands.appGetVisualsUnitParts(toSortedModArgs(mods))),
    ),
    getUnitViewerCatalog: invoke("getUnitViewerCatalog", (commands, mods: Mod[]) =>
      parseMember(() => commands.appGetUnitViewerCatalog(toSortedModArgs(mods))),
    ),
    getUnitViewerDetails: invoke("getUnitViewerDetails", (commands, sessionId: string, unitKey: string) =>
      parseMember(() => commands.appGetUnitViewerDetails(sessionId, unitKey)),
    ),
    getUnitViewerAnimationBinClips: invoke(
      "getUnitViewerAnimationBinClips",
      (commands, sessionId: string, tableName: string, profile: string = "ground") =>
        parseMember(() => commands.appGetUnitViewerAnimationBinClips(sessionId, tableName, profile)),
    ),
    getUnitViewerSkeletonAnim: invoke("getUnitViewerSkeletonAnim", (commands, sessionId: string, assetPath: string) =>
      parseMember(() => commands.appGetUnitViewerSkeletonAnim(sessionId, assetPath)),
    ),
    getUnitViewerVariantMeshCatalog: invoke(
      "getUnitViewerVariantMeshCatalog",
      (commands, sessionId: string, assetPath: string) =>
        parseMember(() => commands.appGetUnitViewerVariantMeshCatalog(sessionId, assetPath)),
    ),
    getVisualsVariantMeshCatalog: invoke(
      "getVisualsVariantMeshCatalog",
      (commands, sessionId: string, assetPath: string) =>
        parseMember(() => commands.appGetVisualsVariantMeshCatalog(sessionId, assetPath)),
    ),
    prewarmUnitViewerAssets: invoke("prewarmUnitViewerAssets", (commands, sessionId: string, assetPaths: string[]) =>
      parseMember(() => commands.appPrewarmUnitViewerAssets(sessionId, Array.isArray(assetPaths) ? assetPaths : [])),
    ),
    readVariantMeshDefinition: invoke("readVariantMeshDefinition", (commands, sessionId: string, fileName: string) =>
      parseMember(() => commands.appReadVariantMeshDefinition(sessionId, fileName)),
    ),
    searchVisualsFiles: invoke(
      "searchVisualsFiles",
      (commands, sessionId: string, query: string, offset: number = 0, limit: number = 1000) =>
        parseMember(() =>
          commands.appSearchVisualsFiles(
            sessionId,
            query,
            Number.isFinite(offset) ? offset : null,
            Number.isFinite(limit) ? limit : null,
          ),
        ),
    ),
    openInAssetEditor: invoke(
      "openInAssetEditor",
      (commands, sessionId: string, packInternalPath: string, mode: "new" | "existing", preferredPackPath?: string) =>
        parseMember(() => commands.appOpenInAssetEditor(sessionId, packInternalPath, mode, preferredPackPath ?? null)),
    ),
    extractVisualsFilesToDirectory: invoke(
      "extractVisualsFilesToDirectory",
      async (
        commands,
        sessionId: string,
        outputDirectory: string,
        filePaths: string[],
        preserveFolders: boolean = true,
        preferredPackPath?: string,
        excludeCommonTextures: boolean = false,
        recursive: boolean = false,
      ) => {
        try {
          return JSON.parse(
            await commands.appExtractVisualsFilesToDirectory({
              sessionId,
              outputDirectory,
              filePaths,
              preserveFolders,
              preferredPackPath: preferredPackPath ?? null,
              excludeCommonTextures,
              recursive,
            }),
          ) as PackExportResult;
        } catch (error) {
          return { ...logFailure(error), writtenCount: 0, skipped: [] } as PackExportResult;
        }
      },
    ),
    getBuildingsCatalog: invoke("getBuildingsCatalog", (commands, mods: Mod[], pendingEdits?: BuildingsEditState) =>
      parseMember(() =>
        commands.appGetBuildingsCatalog({ mods: toSortedModArgs(mods), pendingRows: toBuildingsPendingRows(pendingEdits) ?? null }),
      ),
    ),
    getBuildingsRegionView: invoke(
      "getBuildingsRegionView",
      (commands, mods: Mod[], query: BuildingsRegionQuery, pendingEdits?: BuildingsEditState) =>
        parseMember(() =>
          commands.appGetBuildingsRegionView({ mods: toSortedModArgs(mods), query, pendingRows: toBuildingsPendingRows(pendingEdits) ?? null }),
        ),
    ),
    getBuildingsCaiRows: invoke(
      "getBuildingsCaiRows",
      (commands, mods: Mod[], chainKey: string, pendingEdits?: BuildingsEditState) =>
        parseMember(() =>
          commands.appGetBuildingsCaiRows({ mods: toSortedModArgs(mods), chainKey, pendingRows: toBuildingsPendingRows(pendingEdits) ?? null }),
        ),
    ),
    getAncillariesCatalog: invoke(
      "getAncillariesCatalog",
      (commands, mods: Mod[], pendingEdits?: AncillariesEditState) =>
        parseMember(() =>
          commands.appGetAncillariesCatalog({ mods: toSortedModArgs(mods), pendingRows: toAncillariesPendingRows(pendingEdits) ?? null }),
        ),
    ),
    getAncillariesDetail: invoke(
      "getAncillariesDetail",
      (commands, mods: Mod[], key: string, pendingEdits?: AncillariesEditState) =>
        parseMember(() =>
          commands.appGetAncillariesDetail({ mods: toSortedModArgs(mods), key, pendingRows: toAncillariesPendingRows(pendingEdits) ?? null }),
        ),
    ),
    getEsfMap: invoke("getEsfMap", (commands, mods: Mod[], campaign?: string) =>
      parseMember(() => commands.appGetEsfMap(toSortedModArgs(mods), campaign ?? null)),
    ),
    onBuildingsDataRebuild: (callback: Parameters<WhmmApi["onBuildingsDataRebuild"]>[0]) =>
      subscribeChannel("onBuildingsDataRebuild", "buildingsDataRebuild", (payload) =>
        callback(placeholderIpcEvent, payload as boolean),
      ),
    exportRegionOwnership: invoke("exportRegionOwnership", (commands, json: string, suggestedName: string) =>
      parseMember(() => commands.appExportRegionOwnership(json, suggestedName)),
    ),
    importRegionOwnership: invoke("importRegionOwnership", (commands, saveName?: string) =>
      parseMember(() => commands.appImportRegionOwnership(saveName ?? null)),
    ),
    exportCampaignSave: invoke(
      "exportCampaignSave",
      (commands, sourcePath: string, edits: Parameters<WhmmApi["exportCampaignSave"]>[1]) =>
        parseMember(() => commands.appExportCampaignSave(sourcePath, campaignEditsToJson(edits as CampaignSaveEdits))),
    ),
    onBackendEvent: (callback: (name: string, payloadJson: string) => void) => {
      const off = deps.subscribeBackendEvents(callback);
      // Electron's remover returns the ipcRenderer (`removeListener`); nobody uses it.
      return () => {
        off();
        return ipcRendererStub as never;
      };
    },
    ...extra,
  };
  Object.assign(api, implemented);
  return api as unknown as WhmmApi;
}

/**
 * `window.require("electron")` for `visuals/modelPreviewApi.ts`, which calls `ipcRenderer.invoke` on 9 channels
 * directly. Under Tauri those reject with the same message as an unported `window.api` invoke.
 */
export function createElectronRequire(
  onUnavailable?: TauriApiDeps["onUnavailable"],
): (moduleName: string) => { ipcRenderer: { invoke: (channel: string) => Promise<never> } } {
  return (moduleName: string) => {
    if (moduleName !== "electron") throw new Error(`Cannot find module '${moduleName}' in the Tauri build`);
    return {
      ipcRenderer: {
        invoke: (channel: string) => {
          onUnavailable?.(channel, "invoke");
          return Promise.reject(new Error(unavailableMessage(channel)));
        },
      },
    };
  };
}
