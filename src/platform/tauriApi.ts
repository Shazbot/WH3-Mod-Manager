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
import type { GameLogListResult, GameLogOpenResult, GameLogSearchResult } from "../gameLogIpc";
import { hasParentSegment, normalizePackFilePath, normalizePackFilePathKey } from "../utility/packFilePathUtils";
import { getPackedFileMimeType, getPackedFileViewerKind } from "../utility/packFileViewing";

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
  openModInViewer: "openModInViewer",
  viewerPackChangedOnDisk: "viewerPackChangedOnDisk",
  setPackSearchResults: "setPackSearchResults",
  setUnsavedPacksData: "setUnsavedPacksData",
  applySavedPackData: "applySavedPackData",
  setDeletedPackFilePaths: "setDeletedPackFilePaths",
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

/**
 * The Rust commands the Tauri build calls for the ported members (`tauriBindings.ts` has them all). The ones that answer a
 * member's JSON text are generated as `Promise<unknown>`: the body is the parsed answer, which `parseMember` casts.
 */
export interface TauriAppCommands extends Pick<
  typeof generatedCommands,
  | "appGetVisualsUnitsData"
  | "appGetVisualsUnitParts"
  | "appGetUnitViewerCatalog"
  | "appGetUnitViewerDetails"
  | "appGetUnitViewerAnimationBinClips"
  | "appGetUnitViewerSkeletonAnim"
  | "appGetUnitViewerVariantMeshCatalog"
  | "appGetVisualsVariantMeshCatalog"
  | "appPrewarmUnitViewerAssets"
  | "appReadVariantMeshDefinition"
  | "appSearchVisualsFiles"
  | "appOpenInAssetEditor"
  | "appExtractVisualsFilesToDirectory"
  | "appGetBuildingsCatalog"
  | "appGetBuildingsRegionView"
  | "appGetBuildingsCaiRows"
  | "appGetAncillariesCatalog"
  | "appGetAncillariesDetail"
  | "appGetEsfMap"
  | "appExportRegionOwnership"
  | "appImportRegionOwnership"
  | "appExportCampaignSave"
  | "appViewerReady"
  | "appViewerOpenPack"
  | "appViewerClosePack"
  | "appViewerWindowClosed"
  | "appRequestOpenViewer"
  | "appViewerReloadPack"
  | "appViewerReadFile"
  | "appViewerRowsForSave"
  | "appViewerPackStage"
  | "appViewerPackSave"
  | "appViewerCreateEmptyPack"
  | "appViewerPackSaveAs"
  | "appViewerExportFiles"
  | "appViewerImportPlan"
  | "appViewerApplyImport"
  | "appViewerPackCatalog"
  | "appViewerBulkRename"
  | "appViewerVanillaFileTree"
  | "appViewerSearchVanillaPackFiles"
  | "appSearchInsidePacks"
  | "appGetDefaultTableVersions"
  | "appGetSchemaDbVersions"
  | "appWriteTextFiles"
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
  appViewerPackFiles(path: string): Promise<string[]>;
  appViewerBulkRename(path: string, searchPattern: string, replaceTarget: string, useRegex: boolean, isDev: boolean, pathFilter: string | null): Promise<string>;
  appViewerPackView(path: string, selectorJson: string | null, getLocs: boolean): Promise<unknown>;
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
  const localViewerDataListeners = new Set<(payload: unknown) => void>();
  const localWindowListeners = new Map<string, Set<(payload: unknown) => void>>();
  const localStagingListeners = new Map<string, Set<(...payload: unknown[]) => void>>();
  const deletedFilesByPack = new Map<string, string[]>();
  const unsavedFilesByPack = new Map<string, Array<Record<string, unknown>>>();
  const emitStaging = (channel: string, ...payload: unknown[]) => {
    if (channel === "setUnsavedPacksData" && typeof payload[0] === "string" && Array.isArray(payload[1])) {
      const packPath = payload[0];
      const incoming = payload[1] as Array<Record<string, unknown>>;
      if (!incoming.length) unsavedFilesByPack.delete(packPath);
      else {
        const files = new Map((unsavedFilesByPack.get(packPath) ?? []).map((file) => [normalizePackFilePathKey(String(file.name ?? "")), file]));
        for (const file of incoming) files.set(normalizePackFilePathKey(String(file.name ?? "")), file);
        const snapshot = [...files.values()];
        unsavedFilesByPack.set(packPath, snapshot);
        payload[1] = snapshot;
      }
    }
    if (channel === "setDeletedPackFilePaths" && typeof payload[0] === "string" && Array.isArray(payload[1])) {
      if (payload[1].length) deletedFilesByPack.set(payload[0], payload[1] as string[]);
      else deletedFilesByPack.delete(payload[0]);
    }
    for (const listener of [...(localStagingListeners.get(channel) ?? [])]) listener(...payload);
  };
  const packViewGeneration = new Map<string, number>();
  const emitPackData = (payload: unknown) => {
    for (const listener of [...localViewerDataListeners]) listener(payload);
  };
  const emitWindowChannel = (channel: string, payload: unknown) => {
    for (const listener of [...(localWindowListeners.get(channel) ?? [])]) listener(payload);
  };
  for (const [name, kind] of Object.entries(API_MEMBER_KINDS) as [WhmmApiMember, ApiMemberKind][]) {
    api[name] = placeholder(name, kind);
  }

  const channelMembers: Record<string, unknown> = {};
  for (const [member, channel] of Object.entries(WINDOW_CHANNEL_MEMBERS)) {
    channelMembers[member] = (callback: (event: never, ...payload: unknown[]) => void) => {
      const localListeners = localWindowListeners.get(channel) ?? new Set<(payload: unknown) => void>();
      localListeners.add((payload) => {
        if ((member === "setUnsavedPacksData" || member === "setDeletedPackFilePaths") && Array.isArray(payload)) callback(placeholderIpcEvent, ...payload);
        else callback(placeholderIpcEvent, payload);
      });
      localWindowListeners.set(channel, localListeners);
      if (member === "setUnsavedPacksData" || member === "setDeletedPackFilePaths") {
        const listeners = localStagingListeners.get(channel) ?? new Set<(...payload: unknown[]) => void>();
        listeners.add((...payload) => callback(placeholderIpcEvent, ...payload));
        localStagingListeners.set(channel, listeners);
      }
      if (deps.listenChannel) deps.listenChannel(channel, (payload) => {
        if ((member === "setUnsavedPacksData" || member === "setDeletedPackFilePaths") && Array.isArray(payload)) {
          const [packPath, files] = payload;
          if (typeof packPath === "string" && Array.isArray(files)) {
            if (member === "setUnsavedPacksData") {
              if (files.length) unsavedFilesByPack.set(packPath, files);
              else unsavedFilesByPack.delete(packPath);
            } else {
              if (files.length) deletedFilesByPack.set(packPath, files);
              else deletedFilesByPack.delete(packPath);
            }
          }
          callback(placeholderIpcEvent, ...payload);
        } else callback(placeholderIpcEvent, payload);
      });
      else noteUnavailable(member, "on");
      return ipcRendererStub;
    };
  }
  channelMembers.setPacksData = (callback: (event: never, payload: unknown) => void) => {
    const listener = (payload: unknown) => callback(placeholderIpcEvent, payload);
    localViewerDataListeners.add(listener);
    return ipcRendererStub;
  };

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
  const requestPackView = async (path: string, table: Parameters<WhmmApi["getPackData"]>[1], getLocs: boolean) => {
    const { commands } = deps;
    if (!commands) {
      noteUnavailable(getLocs ? "getPackDataWithLocs" : "getPackData", "send");
      return;
    }
    const selector = table
      ? JSON.stringify({ kind: "table", dbName: table.dbName, dbSubname: table.dbSubname, ...(table.dbFolder !== undefined ? { dbFolder: table.dbFolder } : {}) })
      : null;
    const key = JSON.stringify([path, selector, getLocs]);
    const generation = (packViewGeneration.get(key) ?? 0) + 1;
    packViewGeneration.set(key, generation);
    try {
      await deps.listenersReady?.();
      const result = await commands.appViewerPackView(path, selector, getLocs);
      if (packViewGeneration.get(key) === generation && result !== null) emitPackData([result]);
    } catch (error) {
      deps.onError?.(`${getLocs ? "getPackDataWithLocs" : "getPackData"}: ${String(error)}`);
    }
  };
  /**
   * The answer of a member: Rust sends its JSON text as the response body unchanged, so `invoke` already resolves to the parsed
   * value. A command that rejects answers `{ success: false, error }` as the Electron handlers do.
   */
  const parseMember = async (call: () => Promise<unknown>): Promise<never> => {
    try {
      return (await call()) as never;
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
    viewerIsReady: send("viewerIsReady", (commands) => commands.appViewerReady()),
    requestOpenModInViewer: send("requestOpenModInViewer", (commands, path: string) => commands.appRequestOpenViewer(path)),
    viewerClosedPack: send("viewerClosedPack", (commands, path: string) => commands.appViewerClosePack(path)),
    setViewerActivePack: send("setViewerActivePack", (commands, path: string) => commands.appViewerOpenPack(path)),
    getPackData: (path: string, table?: Parameters<WhmmApi["getPackData"]>[1]) => requestPackView(path, table, false),
    getPackDataWithLocs: (path: string, table?: Parameters<WhmmApi["getPackDataWithLocs"]>[1]) => requestPackView(path, table, true),
    reloadPackForViewer: invoke("reloadPackForViewer", async (commands, path: string) => {
      try {
        return (await commands.appViewerReloadPack(path)) as Awaited<ReturnType<WhmmApi["reloadPackForViewer"]>>;
      } catch (error) {
        return { success: false, error: String(error) };
      }
    }),
    readFileFromPack: invoke("readFileFromPack", async (commands, path: string, fileName: string) => {
      try {
        const viewerKind = getPackedFileViewerKind(fileName);
        if (!viewerKind) return { success: false, error: "Unsupported file type" };
        const result = (await commands.appViewerReadFile(path, fileName, viewerKind === "image", viewerKind === "image")) as { found?: boolean; text?: string; base64?: string; mimeType?: string };
        if (!result.found) return { success: false, error: `File "${fileName}" not found in pack` };
        if (viewerKind === "image") {
          if (!result.base64) return { success: false, error: "Image data is unavailable" };
          return { success: true, base64: result.base64, mimeType: result.mimeType || getPackedFileMimeType(fileName) };
        }
        if (result.text === undefined) return { success: false, error: "File has no readable content" };
        return { success: true, text: result.text };
      } catch (error) {
        return { success: false, error: String(error) };
      }
    }),
    getPackRowsForSave: invoke("getPackRowsForSave", async (commands, path: string, tables: string[], includeLocs: boolean) =>
      (await commands.appViewerRowsForSave(path, tables, includeLocs)) as Awaited<ReturnType<WhmmApi["getPackRowsForSave"]>>,
    ),
    saveDBTableEdits: invoke("saveDBTableEdits", async (commands, path: string, packedFile: Parameters<WhmmApi["saveDBTableEdits"]>[1]) => {
      try {
        if (packedFile.readOnly || packedFile.parseError || !packedFile.schemaFields || !packedFile.tableSchema) {
          return { success: false, error: `Cannot save unreadable DB table "${packedFile.name}"` };
        }
        const isLoc = packedFile.name.toLowerCase().endsWith(".loc");
        const operation = { kind: isLoc ? "upsertLoc" : "upsertDb", name: packedFile.name, schemaFields: packedFile.schemaFields, tableSchema: packedFile.tableSchema,
          ...(!isLoc ? { version: packedFile.version ?? null, dbPreamble: Array.from(packedFile.dbPreamble ?? []) } : {}) };
        await commands.appViewerPackStage(path, JSON.stringify([operation]), false);
        emitStaging("setUnsavedPacksData", path, [packedFile]);
        return { success: true };
      } catch (error) { return { success: false, error: String(error) }; }
    }),
    saveTextPackedFileEdits: invoke("saveTextPackedFileEdits", async (commands, path: string, filePath: string, text: string) => {
      try {
        await commands.appViewerPackStage(path, JSON.stringify([{ kind: "upsertText", name: filePath, text }]), false);
        emitStaging("setUnsavedPacksData", path, [{ name: filePath, file_size: new TextEncoder().encode(text).length, start_pos: -1, text }]);
        return { success: true };
      } catch (error) { return { success: false, error: String(error) }; }
    }),
    deletePackedFiles: invoke("deletePackedFiles", async (commands, path: string, filePaths: string[]) => {
      try {
        await commands.appViewerPackStage(path, JSON.stringify(filePaths.map((name) => ({ kind: "delete", name }))), false);
        const deleted = [...new Set([...(deletedFilesByPack.get(path) ?? []), ...filePaths])];
        deletedFilesByPack.set(path, deleted);
        emitStaging("setDeletedPackFilePaths", path, deleted);
        const deletedKeys = new Set(filePaths.map(normalizePackFilePathKey));
        const nextSnapshots = (unsavedFilesByPack.get(path) ?? []).filter((file) => !deletedKeys.has(normalizePackFilePathKey(String(file.name ?? ""))));
        unsavedFilesByPack.set(path, nextSnapshots);
        emitStaging("setUnsavedPacksData", path, nextSnapshots);
        return { success: true, removedPaths: filePaths };
      } catch (error) { return { success: false, error: String(error) }; }
    }),
    renamePackedFilesInPack: invoke("renamePackedFilesInPack", async (commands, path: string, entries: Parameters<WhmmApi["renamePackedFilesInPack"]>[1]) => {
      try {
        if (!entries.length) return { success: true, removedPaths: [] };
        const sources = entries.map((entry) => normalizePackFilePath(entry.originalPath));
        const destinations = entries.map((entry) => normalizePackFilePath(entry.newPath));
        if (sources.some((value, i) => !value || !destinations[i] || hasParentSegment(destinations[i]))) {
          return { success: false, error: "Invalid rename path" };
        }
        if (new Set(sources.map(normalizePackFilePathKey)).size !== sources.length) {
          return { success: false, error: "A source file is listed more than once" };
        }
        if (new Set(destinations.map(normalizePackFilePathKey)).size !== destinations.length) {
          return { success: false, error: "Multiple files would be written to the same destination" };
        }
        const existing = await commands.appViewerPackFiles(path);
        const stagedFiles = unsavedFilesByPack.get(path) ?? [];
        const deletedKeys = new Set((deletedFilesByPack.get(path) ?? []).map(normalizePackFilePathKey));
        const visibleExisting = existing.filter((name) => !deletedKeys.has(normalizePackFilePathKey(name)));
        const existingKeys = new Set([...visibleExisting, ...stagedFiles.map((file) => String(file.name ?? ""))].map(normalizePackFilePathKey));
        const sourceKeys = new Set(sources.map(normalizePackFilePathKey));
        for (let i = 0; i < entries.length; i++) {
          if (!existingKeys.has(normalizePackFilePathKey(sources[i]))) return { success: false, error: `Could not find "${sources[i]}" in the pack` };
          const destKey = normalizePackFilePathKey(destinations[i]);
          if (existingKeys.has(destKey) && !sourceKeys.has(destKey)) return { success: false, error: `The destination already exists: ${destinations[i]}` };
        }
        const snapshots = sources.map((name) => stagedFiles.find((file) => normalizePackFilePathKey(String(file.name ?? "")) === normalizePackFilePathKey(name)));
        const operationsForDestinations: Array<Record<string, unknown>> = [];
        const outputSnapshots: Array<Record<string, unknown>> = [];
        for (let i = 0; i < sources.length; i++) {
          const snapshot = snapshots[i];
          if (snapshot?.schemaFields && snapshot.tableSchema) {
            const isLoc = sources[i].toLowerCase().endsWith(".loc");
            operationsForDestinations.push({ kind: isLoc ? "upsertLoc" : "upsertDb", name: destinations[i], schemaFields: snapshot.schemaFields, tableSchema: snapshot.tableSchema,
              ...(!isLoc ? { version: snapshot.version ?? null, dbPreamble: Array.from((snapshot.dbPreamble as number[] | undefined) ?? []) } : {}) });
            outputSnapshots.push({ ...snapshot, name: destinations[i] });
          } else if (typeof snapshot?.text === "string") {
            operationsForDestinations.push({ kind: "upsertText", name: destinations[i], text: snapshot.text });
            outputSnapshots.push({ ...snapshot, name: destinations[i] });
          } else if (typeof snapshot?.bytesBase64 === "string") {
            operationsForDestinations.push({ kind: "upsertBytes", name: destinations[i], bytesBase64: snapshot.bytesBase64 });
            outputSnapshots.push({ ...snapshot, name: destinations[i] });
          } else {
            const result = await commands.appViewerReadFile(path, sources[i], true, false) as { found?: boolean; bytesBase64?: string };
            if (!result.found || result.bytesBase64 == null) return { success: false, error: `Could not read "${sources[i]}" for rename` };
            operationsForDestinations.push({ kind: "upsertBytes", name: destinations[i], bytesBase64: result.bytesBase64 });
            outputSnapshots.push({ name: destinations[i], file_size: 0, start_pos: -1, bytesBase64: result.bytesBase64 });
          }
        }
        // Delete every source first, then upsert every destination. This preserves swaps and
        // case-only renames under Rust's sequential overlay operations.
        const operations = [
          ...sources.map((name) => ({ kind: "delete", name })),
          ...operationsForDestinations,
        ];
        await commands.appViewerPackStage(path, JSON.stringify(operations), false);
        const oldDeleted = deletedFilesByPack.get(path) ?? [];
        const nextDeleted = [...new Set([...oldDeleted, ...sources])].filter((name) => !destinations.some((dest) => normalizePackFilePathKey(dest) === normalizePackFilePathKey(name)));
        deletedFilesByPack.set(path, nextDeleted);
        emitStaging("setDeletedPackFilePaths", path, nextDeleted);
        const movedSourceKeys = new Set(sources.map(normalizePackFilePathKey));
        const nextSnapshots = [...stagedFiles.filter((file) => !movedSourceKeys.has(normalizePackFilePathKey(String(file.name ?? "")))), ...outputSnapshots];
        unsavedFilesByPack.set(path, nextSnapshots);
        emitStaging("setUnsavedPacksData", path, nextSnapshots);
        return { success: true, removedPaths: sources };
      } catch (error) { return { success: false, error: String(error) }; }
    }),
    copyPackedFileToPack: invoke("copyPackedFileToPack", async (commands, sourcePackPath: string, filePath: string, targetPackPath: string, overwriteExisting = false, destinationFilePath?: string) => {
      try {
        if (!sourcePackPath || !filePath || !targetPackPath) return { success: false, error: "A source pack, file, and target pack are required" };
        if (sourcePackPath.replaceAll("/", "\\").toLowerCase() === targetPackPath.replaceAll("/", "\\").toLowerCase()) return { success: false, error: "The destination must be a different pack" };
        const sourceName = normalizePackFilePath(filePath);
        const targetName = normalizePackFilePath(destinationFilePath || sourceName);
        if (!sourceName || !targetName || hasParentSegment(targetName)) return { success: false, error: "Invalid packed-file path" };
        const dbMatch = /^(?:db|unusedtables)\\([^\\]+)\\/i.exec(sourceName);
        if (dbMatch && !destinationFilePath) return { success: false, tableNameRequired: true, targetPackPath, filePath: sourceName, tableName: dbMatch[1] };
        const names = await commands.appViewerPackFiles(targetPackPath);
        const targetStaged = unsavedFilesByPack.get(targetPackPath) ?? [];
        const targetDeletedKeys = new Set((deletedFilesByPack.get(targetPackPath) ?? []).map(normalizePackFilePathKey));
        const visibleNames = [...names, ...targetStaged.map((file) => String(file.name ?? ""))]
          .filter((name) => !targetDeletedKeys.has(normalizePackFilePathKey(name)));
        const targetExists = visibleNames.some((name) => normalizePackFilePathKey(name) === normalizePackFilePathKey(targetName));
        const destinationDbMatch = /^(?:db|unusedtables)\\([^\\]+)\\/i.exec(targetName);
        if (dbMatch && destinationDbMatch && destinationFilePath && !overwriteExisting &&
            visibleNames.some((name) => {
              const match = /^(?:db|unusedtables)\\([^\\]+)\\/i.exec(name);
              return match?.[1].toLowerCase() === destinationDbMatch[1].toLowerCase();
            })) {
          return { success: false, targetPackPath, filePath: targetName, error: `The destination already contains a table named "${destinationDbMatch[1]}"` };
        }
        if (targetExists && !overwriteExisting) return { success: false, overwriteRequired: true, targetPackPath, filePath: targetName };
        const read = await commands.appViewerReadFile(sourcePackPath, sourceName, true, false) as { found?: boolean; bytesBase64?: string };
        if (!read.found || read.bytesBase64 == null) return { success: false, error: `File "${sourceName}" not found in pack` };
        await commands.appViewerPackStage(targetPackPath, JSON.stringify([{ kind: "upsertBytes", name: targetName, bytesBase64: read.bytesBase64 }]), false);
        emitStaging("setUnsavedPacksData", targetPackPath, [{ name: targetName, file_size: 0, start_pos: -1, bytesBase64: read.bytesBase64 }]);
        return { success: true, targetPackPath, filePath: targetName };
      } catch (error) { return { success: false, error: String(error) }; }
    }),
    savePackWithUnsavedFiles: invoke("savePackWithUnsavedFiles", async (commands, path: string) => {
      try {
        const savedFileData = unsavedFilesByPack.get(path) ?? [];
        const deletedFilePaths = deletedFilesByPack.get(path) ?? [];
        const result = (await commands.appViewerPackSave(path)) as Awaited<ReturnType<WhmmApi["savePackWithUnsavedFiles"]>>;
        if (result.success) {
          if (result.replacedOriginal) {
            emitWindowChannel("applySavedPackData", { packPath: path, savedFileData, deletedFilePaths });
          }
          emitStaging("setUnsavedPacksData", path, []);
          emitStaging("setDeletedPackFilePaths", path, []);
        }
        return result;
      } catch (error) { return { success: false, error: String(error) }; }
    }),
    savePackAsWithUnsavedFiles: invoke("savePackAsWithUnsavedFiles", async (commands, path: string, newPackName: string, newPackDirectory: string, overwriteExisting = false) => {
      try {
        const result = (await commands.appViewerPackSaveAs(path, newPackName, newPackDirectory, overwriteExisting)) as Awaited<ReturnType<WhmmApi["savePackAsWithUnsavedFiles"]>>;
        if (result.success) {
          emitStaging("setUnsavedPacksData", path, []);
          emitStaging("setDeletedPackFilePaths", path, []);
        }
        return result;
      } catch (error) { return { success: false, error: String(error) }; }
    }),
    createNewPack: invoke("createNewPack", async (commands, packName: string, packDirectory: string) =>
      (await commands.appViewerCreateEmptyPack(packName, packDirectory)) as Awaited<ReturnType<WhmmApi["createNewPack"]>>,
    ),
    exportPackedFilesToDirectory: invoke("exportPackedFilesToDirectory", async (commands, path: string, directory: string, files: string[] | "all") =>
      (await commands.appViewerExportFiles(path, directory, JSON.stringify(files))) as Awaited<ReturnType<WhmmApi["exportPackedFilesToDirectory"]>>,
    ),
    planPackImportFromDisk: invoke("planPackImportFromDisk", async (commands, path: string, sources: Parameters<WhmmApi["planPackImportFromDisk"]>[1], targetFolder: string) => {
      const unsaved = (unsavedFilesByPack.get(path) ?? []).map((file) => String(file.name ?? ""));
      return (await commands.appViewerImportPlan(path, JSON.stringify(sources), targetFolder, JSON.stringify(unsaved))) as Awaited<ReturnType<WhmmApi["planPackImportFromDisk"]>>;
    }),
    applyPackImportFromDisk: invoke("applyPackImportFromDisk", async (commands, path: string, items: Parameters<WhmmApi["applyPackImportFromDisk"]>[1]) => {
      try {
        const result = await commands.appViewerApplyImport(path, JSON.stringify(items)) as Awaited<ReturnType<WhmmApi["applyPackImportFromDisk"]>> & { importedFiles?: Array<{ packFilePath: string; file_size: number }> };
        const succeeded = result.importedFiles?.map((file) => ({ name: file.packFilePath, file_size: file.file_size, start_pos: -1 })) ?? [];
        if (succeeded.length) emitStaging("setUnsavedPacksData", path, succeeded);
        return result;
      } catch (error) { return { success: false, importedCount: 0, errors: [{ diskPath: "", message: String(error) }] }; }
    }),
    getViewerPackCatalog: invoke("getViewerPackCatalog", async (commands) => {
      try { return (await commands.appViewerPackCatalog()) as Awaited<ReturnType<WhmmApi["getViewerPackCatalog"]>>; }
      catch (error) { return { success: false, error: String(error) }; }
    }),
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
    getPackFilesList: invoke("getPackFilesList", (commands, path: string) => commands.appViewerPackFiles(path)),
    renamePackedFiles: invoke("renamePackedFiles", async (commands, path: string, searchPattern: string, replaceTarget: string, useRegex: boolean, isDev = false, pathFilter?: string) => {
      const raw = await commands.appViewerBulkRename(path, searchPattern, replaceTarget, useRegex, isDev, pathFilter ?? null);
      const result = JSON.parse(raw) as { renamedCount?: number };
      if ((result.renamedCount ?? 0) > 0) emitWindowChannel("viewerPackChangedOnDisk", path);
    }),
    getVanillaPackFileTree: invoke("getVanillaPackFileTree", async (commands, path: string, prefix: string) => {
      try { return (await commands.appViewerVanillaFileTree(path, prefix)) as Awaited<ReturnType<WhmmApi["getVanillaPackFileTree"]>>; }
      catch (error) { return { success: false, error: String(error) }; }
    }),
    searchVanillaPackFiles: invoke("searchVanillaPackFiles", async (commands, path: string, query: string) => {
      try { return (await commands.appViewerSearchVanillaPackFiles(path, query)) as Awaited<ReturnType<WhmmApi["searchVanillaPackFiles"]>>; }
      catch (error) { return { success: false, error: String(error) }; }
    }),
    searchInsidePacks: send("searchInsidePacks", async (commands, searchTerm: string, mods: Mod[]) => {
      try {
        const result = await commands.appSearchInsidePacks(searchTerm, JSON.stringify(mods.map((mod) => mod.path)));
        emitWindowChannel("setPackSearchResults", result);
      } catch (error) {
        deps.onError?.(`searchInsidePacks: ${String(error)}`);
        emitWindowChannel("setPackSearchResults", []);
      }
    }),
    getDataFolder: invoke("getDataFolder", async (commands) => (await commands.appGetDataFolder()) ?? undefined),
    getDefaultTableVersions: invoke("getDefaultTableVersions", async (commands) => {
      try { return (await commands.appGetDefaultTableVersions()) as Record<string, number>; }
      catch { return {}; }
    }),
    getDBNameToDBVersions: invoke("getDBNameToDBVersions", async (commands) => {
      try {
        return (await commands.appGetSchemaDbVersions()) as Awaited<
          ReturnType<WhmmApi["getDBNameToDBVersions"]>
        >;
      } catch {
        return {};
      }
    }),
    writeTextFilesToDirectory: invoke(
      "writeTextFilesToDirectory",
      async (commands, baseDirectory: string, files: { relativePath: string; content: string }[]) => {
        try {
          return (await commands.appWriteTextFiles(baseDirectory, JSON.stringify(files))) as Awaited<ReturnType<WhmmApi["writeTextFilesToDirectory"]>>;
        } catch (error) {
          return { success: false, error: String(error) };
        }
      },
    ),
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
          return (await commands.appExtractVisualsFilesToDirectory({
            sessionId,
            outputDirectory,
            filePaths,
            preserveFolders,
            preferredPackPath: preferredPackPath ?? null,
            excludeCommonTextures,
            recursive,
          })) as PackExportResult;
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
