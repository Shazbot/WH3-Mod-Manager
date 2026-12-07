import assert from "assert";
import {
  DEFAULT_DB_TABLE_ROOT,
  UNUSED_DB_TABLE_ROOT,
  getDBPackedFilePath,
  isLocPackedFilePath,
  parseDBTablePath,
  parseLiveDBTablePath,
} from "./utility/packFileHelpers";
import { planSaveAs } from "./utility/saveAsPlan";
import { planPackImport, type PackImportItem, type PackImportSource } from "./utility/packImportPlan";
import { hasParentSegment, normalizePackFilePath, normalizePackFilePathKey } from "./utility/packFilePathUtils";
import type { PackFileRenameEntry } from "./utility/packFileRenamePlan";
import { resolveExportOutputPath } from "./utility/exportPaths";
import { buildRpfmTsvContent, getRpfmTsvExportPath } from "./utility/rpfmTsv";
import { buildImportedPackedFile } from "./utility/packImportStaging";
import { compareFilesByteForByte } from "./utility/fileComparison";
import { createSharedAsyncLoader, forEachWithConcurrency } from "./utility/packHeaderStartup";
import { invalidateCustomizableModPath } from "./utility/customizableModsState";
import { packMetadataNative } from "./utility/packMetadataNative";
import { encodeDdsAsPng, encodeDdsMipAsPng } from "./esfMap/dds";
import { inspectDdsLayout } from "./utility/ddsLayout";
import { createInFlightTableRequests } from "./components/viewer/inFlightTableRequests";
import { createSerializedBuilds } from "./utility/serializedBuilds";
import type { PackRowsForSave } from "./utility/packRowsForSave";
import type { PackHeaderData as NativePackHeaderData, PackStageOperation } from "./backend/bindings";
import {
  isPackedFlowName,
  normalizePackedFlowName,
  orderFlowPackCatalog,
  type FlowPackCatalogEntry,
} from "./nodeGraph/flowPackOperations";
import {
  findOnnxShortestForwardPaths,
  getOnnxColumnBindingOptions,
  inferOnnxInputBinding,
  inferOnnxOutputBinding,
  isSafeOnnxPackPath,
  joinOnnxPackPath,
  parseOnnxBundleMetadata,
  parseOnnxModelTarget,
  selectOnnxSchemaVersions,
  validateOnnxBundlePaths,
} from "./nodeGraph/onnxFlow";
import { inspectStandaloneOnnxBytes } from "./nodeGraph/onnxInference";
import { extractBinAnimClipPaths, pickBinStandingEntry } from "./visuals/twAnimBin";
import { findTechAnimationFallback, parseTwAnimSkeleton } from "./visuals/twAnimSkeleton";
import { findUnitViewerAssetFiles, getUnitViewerAssetCandidates } from "./unitViewer/assets";
import { buildVariantMeshCatalog, type VariantMeshCatalog } from "./visuals/variantMesh";
import { BUILDINGS_TABLES } from "./buildingsData/data";
import { LOC_TABLE, newRowsByTable, type BuildingsEditState } from "./buildingsData/edits";
import type {
  BuildingsCaiRowsResponse,
  BuildingsRegionQuery,
  BuildingsRegionViewResponse,
} from "./buildingsData/types";
import {
  buildBuildingsBuildArgs,
  buildingsCoreCacheRelativePath,
  buildingsTablePathPrefixes,
  isBuildingsModelGone,
} from "./backend/buildings";
import { newRowsByTable as ancillariesNewRowsByTable, type AncillariesEditState } from "./ancillariesData/edits";
import type { AncillariesDetailResponse, AncillaryAbilityTooltips } from "./ancillariesData/types";
import {
  ANCILLARIES_TABLE_NAMES,
  ancillariesCoreCacheRelativePath,
  ancillariesTablePathPrefixes,
  buildAncillariesBuildArgs,
  isAncillariesModelGone,
} from "./backend/ancillaries";
import { resolveEsfMapCachedImage } from "./esfMap/cache";
import { readCampaignSaveMap, writeCampaignSave } from "./esfMap/campaignSave";
import type { EsfMapDiplomacyIconUrls } from "./esfMap/types";
import {
  buildEsfMapArgs,
  esfMapResponseText,
  slotTemplateResourceMap,
  startposSlotTemplatesCachePath,
} from "./backend/esfMap";
import { getVanillaLocalisationPackPaths as getVanillaLocalisationPackPathsFor } from "./vanillaLocCache/packs";
import { ensureMainVanillaLocCachePath } from "./vanillaLocCache/main";
import { resolveSearchTargets } from "./globalSearch/plan";
import { createProgressThrottle } from "./globalSearch/progressThrottle";
import type {
  GlobalSearchProgress,
  GlobalSearchRequest,
  GlobalSearchResponse,
  GlobalSearchResultBatch,
} from "./globalSearch/types";
import {
  clearVisualsMemoryCache,
  createEmptyVisualsDataCache,
  getCurrentVisualsPackCacheEntry,
  getCurrentVisualsModSegment,
  getOrCreateVisualsModSegment,
  getOrCreateVisualsPackCacheEntry,
  getVisualsFilesFromNames,
  loadVisualsModSegments,
  loadVanillaVisualsCache,
  mergeVisualsFileContributions,
  saveVisualsModSegments,
  saveVanillaVisualsCache,
  VISUALS_CACHE_DIR,
  visualsModSegmentKey,
  type VisualsFileResult,
  type VisualsModSegment,
  type VisualsModSegments,
  type VisualsPackCacheEntry,
  type VisualsPackCacheIdentity,
  type VisualsTableContribution,
  type VisualsVanillaSignatureInputs,
} from "./visuals/cache";
import { toVariantMeshDefinitionPath } from "./visuals/paths";
import { buildVisualsUnitsArgs, buildVisualsUnitsResponse, visualsUnitsCacheFileName } from "./backend/visualsUnits";
import {
  collectVisualDependencyClosure,
  getSupportedVisualDependencyExtension,
  getSupportedVisualReferences,
  getVisualMaterialFactionTextures,
  type VisualDependencyClosure,
} from "./visuals/dependencies";
import { canUseVanillaDbCacheForPack, closeVanillaDbCacheReaders } from "./vanillaDbCache/store";
import { getMainVanillaDbCachePath } from "./vanillaDbCache/main";
import { setVanillaDbCacheBuildProgressReporter } from "./vanillaDbCache/progress";
import bs from "binary-search";
import { compress as zstdCompress, decompress as zstdDecompress } from "./native/zstd";
import * as cheerio from "cheerio";
import { CONTENT_FOLDER_FILTERS, MOD_FOLDER_FILTERS, watchFiles } from "./utility/watchNative";
import { createScanRuns, createWatcherOwner, type ScanRun, type WatcherSet } from "./modScanLifecycle";
import { format } from "date-fns";
import electronLog from "electron-log/main";
import { app, BrowserWindow, clipboard, dialog, ipcMain, shell } from "electron";
import { showOpenDialog } from "./openDialog";
import windowStateKeeper from "electron-window-state";
import * as fs from "fs";
import * as fsExtra from "fs-extra";
import { createHash, randomInt, randomUUID } from "node:crypto";
import * as net from "node:net";
import debounce from "just-debounce-it";
import fetch from "node-fetch";
import * as nodePath from "path";
import { getTrimmedMixerStartpos } from "./mixerStartpos";
import { ensureLuaSocketDll, luaSocketDllResourcePath, luaSocketLoaderScript } from "./luaSocket";
import { version } from "react";
import {
  blockAppConfigWrites,
  readAppConfig,
  setAppConfigErrorReporter,
  setStartingConfig,
  writeAppConfig,
} from "./appConfigFunctions";
import { applyConfigSavePayloadToAppData } from "./config/applyConfigSavePayload";
import appData, { GameFolderPaths } from "./appData";
import type { SerializedNode, SerializedConnection } from "./nodeGraph/types";
import { writeGeneratedPack } from "./backend/generatedPack";
import i18n from "./configs/i18next.config";
import { buildDBIndirectReferences, buildDBReferenceTree } from "./DBClone";
import { closeSavesWatcher, getSaveFiles, getSavesFolderPath, setupSavesWatcher } from "./gameSaves";
import { stopGameLogWatchers } from "./gameLogIpc";
import { removeFromPackFileCollisions } from "./modCompat/packFileCollisions";
import { removeFromPackTableCollisions } from "./modCompat/packTableCollisions";
import {
  fetchModData,
  getContentModInFolder,
  getCustomMod,
  getDataMod,
  getFolderPaths,
  getLastUpdated,
  getMods,
  type ScanSource,
} from "./modFunctions";
import {
  DATA_MOD_SOURCE_ID,
  getModSourceId,
  getWorkshopModSyncItems,
  insertCustomSourceAfterData,
  getModSourceKind,
  isWorkshopMod,
  normalizeModSourceOrder,
  WORKSHOP_MOD_SOURCE_ID,
} from "./modSources";
import { getModSortName, sortByNameAndLoadOrder } from "./modSortingHelpers";
import {
  findListedPack,
  findListedWorkshopMod,
  isInScannedModFolder,
  normalizePathForCompare,
  removeDataEntry,
  removeDataLinkPointingAt,
  removeHelperFolder,
  removeUserPack,
  removeWorkshopFolder,
  resetUploadFolder,
  uploadFolderFor,
  type DeleteOutcome,
  type DeleteRoots,
} from "./utility/userModDelete";
import { COPY_CONCURRENCY, modFileActionsNative, statExists } from "./utility/modFileActionsNative";
import { isRegisteredModThumbnailPath } from "./modThumbnailAssets";
import {
  createModdingFolderPacks,
  replaceEnabledModsWithGeneratedPacks,
  WHMM_MODDING_FOLDER,
  type ModdingFolderPackResult,
} from "./moddingFolderPacks";
import { serializeSharedModList } from "./sharedModList";
import { parseUsedMods } from "./usedMods";
import { readPackHeader } from "./packFileHandler";
import { executeFlowsForPack } from "./launchFlows";
import {
  applyFlowReplacements,
  checkCachedFlowOutputs,
  finalizeFlowLaunchOutputs,
  storeFlowCacheEntry,
  type FlowOutputStamp,
  isCurrentFlowExecutionCache,
  type FlowOutcome,
} from "./launchFlowOutputs";
import { setOpenModInViewer, windows } from "./mainWindows";
import {
  appendCollisions,
  appendPacksData,
  getDefaultTableVersions as getDefaultTableVersionsTs,
  packReads,
  readModsByPath,
  readPackRegistered,
} from "./packsDataLoader";
import {
  fakeUpdateModPack,
  chunkSchemaIntoRows,
  prepareLaunchOverwritePacks,
  getDBVersion,
  getPacksInSave,
  getPackViewData,
  preparePackedFileForViewer,
  readFromExistingPack,
  decompressPackedPayload,
  readPack,
  resolveKeyValue,
  serializePackFileDataToBuffer,
  typeToBuffer,
  writeStartGamePack,
  writePack,
} from "./packFileSerializer";
import {
  AmendedSchemaField,
  DBField,
  DBVersion,
  LocFields,
  LocVersion,
  NewPackedFile,
  Pack,
  PackCollisions,
  PackedFile,
  PackHeader,
} from "./packFileTypes";
import { resolveTable } from "./resolveTable";
import {
  DBNameToDBVersions,
  gameToDBFieldsThatReference,
  gameToReferences,
  getSchemaFileName,
  getSchemaFilePath,
  getSchemaForGame,
  initializeAllSchemaForGame,
} from "./schema";
import { schemaNative } from "./utility/schemaNative";
import { normalizeSkillIconPath } from "./skills";
import { loadIconsFromPacks } from "./skillsData/cache";
import {
  backendErrorCode,
  buildSkillsBuildArgs,
  buildSkillsHandleKey,
  groupIconLoadsByPack,
  isSkillsModelGone,
  skillsCoreCacheRelativePath,
  skillsTablePathPrefixes,
} from "./backend/skills";
import { buildTechBuildArgs, isTechModelGone, techCoreCacheRelativePath, techTablePathPrefixes } from "./backend/tech";
import {
  buildUnitViewerBuildArgs,
  isUnitViewerModelGone,
  unitViewerCoreCacheRelativePath,
  unitViewerTablePathPrefixes,
} from "./backend/unitViewer";
import type { IconLoad, SkillsQueryArgs } from "./backend/bindings";
import {
  clearIconAssets,
  iconAssetUrl,
  registerAssetProtocol,
  registerIconAssets,
  unitAssetUrl,
  type AssetBytes,
} from "./assetProtocol";
import { forkSteamWorker as fork, terminateSteamWorker } from "./steamWorker";
import {
  captureMainVanillaPackIndexRequest,
  filesUnderPrefixMainVanillaPackIndex,
  getConfirmedMainVanillaPackIndexNumber,
  getMainVanillaPackPaths,
  resolveMainVanillaPackIndex,
  selectMainVanillaPackPathsToSearch,
} from "./vanillaPackIndex/main";
import {
  captureFeatureInputs,
  ensureFeatureHandle,
  getFeatureDbCachePath,
  prepareFeatureInputs,
  type FeatureCapture,
} from "./backend/featureInputs";
import { DEGRADED_RETRY_MS, degradedStateOf, needsDegradedRebuild, type DegradedState } from "./utility/degradedHandle";
import type { VanillaPackIndexArg } from "./backend/bindings";
import { getVanillaPackPathsInLoadOrder } from "./utility/vanillaPackPaths";
import { ensureNativeVanillaPackFilesCache } from "./vanillaCacheNative";
import { openNativePackReaderAsync, type CorePackEntry } from "./packCore";
import {
  getCurrentVanillaPackIndex,
  releasePackFileCachesAfterLaunch,
  saveVanillaPackFilesCache,
  shouldUseVanillaPackFilesCacheWriter,
} from "./vanillaPackFilesCache";
import { addRecentPackPath, recentPackPathsEqual, sanitizeRecentPackPaths } from "./utility/recentPackPaths";
import {
  gameToGameName,
  gameToPackWithDBTablesName,
  gameToProcessName,
  gameToSteamId,
  gameToSupportedGameOptions,
  gameToVanillaPacksData,
  vanillaPackNames,
  supportedGameOptions,
  supportedGameOptionToStartGameOption,
  supportsCompression,
  SupportedGames,
  supportedGames,
  SupportedLanguage,
} from "./supportedGames";
import { writeLaunchOptionPack } from "./launchOptionPack";
import { tryOpenFile } from "./utility/fileHelpers";
import { findLatestScriptLog } from "./utility/logPaths";
import {
  decodePackedTextBuffer,
  getPackedFileMimeType,
  getPackedFileViewerKind,
  isDdsPackedFilePath,
} from "./utility/packFileViewing";
import { refreshMainLoadOrderRules, setMainLoadOrderRules } from "./mainLoadOrderRules";
import { replaceModLoadOrderRules } from "./loadOrderRules";
import {
  isLoadOrderRulesPackedFilePath,
  LOAD_ORDER_RULES_PACKED_FILE_PATH,
  parseLoadOrderRulesFile,
} from "./utility/loadOrderRulesFile";
import { collator, comparePackedFileNames } from "./utility/packFileSorting";
import {
  buildGameLaunchArguments,
  launchGame,
  resolveGameLaunchPlan,
  writeSteamAppIdFile,
  writeSteamAppIdText,
  checkGameNotRunning,
  type LaunchModList,
  stageLaunchModdingPacks,
  writeModListFile,
} from "./utility/gameLaunch";
import { beginGameLaunch } from "./appControl/launchOutcome";
import type { InspectIdentity, NativePatchesAttempt, NativePatchesSkipped } from "./backend/bindings";
import { buildNativePatchLaunchPlan, readNativePatchPackEntry, type NativePatchPack } from "./nativePatches/planner";
import type { NativePatchFlowRuntimeContribution } from "./nativePatches/flowTemplate";
import { parseNativePatchFlowTemplate } from "./nativePatches/flowTemplate";
import { createFlowExecutionContext } from "./flowExecutionSupport";
import { launchNativePatchPlan, nativePatchHelperResourceCandidates } from "./nativePatches/launch";
import {
  discardNativePatchHandle,
  launchNativePatches,
  listNativePatchFlowTemplatesNatively,
  nativePatchesNative,
  prepareNativePatches,
} from "./utility/nativePatchesNative";
import type { NativePatchSkippedPackage } from "./nativePatches/manifest";
import { NativePatchPackageError } from "./nativePatches/failurePolicy";
import { nativePatchUserMessage } from "./nativePatches/messages";
import {
  cleanupWorkshopModStaging,
  getWorkshopModStagingFolderInfo,
  buildWorkshopStagingWorkingDirectoryLines,
  stageWorkshopMods,
  type WorkshopStagingOptimizerOutcome,
  WorkshopModStagingError,
  WORKSHOP_MOD_STAGING_FOLDER,
  type WorkshopStagingProgress,
  type WorkshopStagingResult,
} from "./utility/workshopModStaging";
import { makeWorkshopStagingProgressEvent } from "./utility/workshopStagingProgressEvent";
import { WORKSHOP_OPTIMIZER_PROFILE_ID } from "./workshopModOptimizer/hostRunner";
import { normalizeWorkshopOptimizerOptions } from "./workshopModOptimizer/options";
import { registerVisualAssetCheckIpc } from "./workshopModOptimizer/visualCheckIpc";
import { registerGameLogIpc } from "./gameLogIpc";
import { createMainCommands, getMainBackend, registerBackendIpc, subscribeBackendEvents } from "./backend/main";
import {
  buildGlobalSearchArgs,
  canceledGlobalSearchResponse,
  createGlobalSearchEventListener,
  failedGlobalSearchResponse,
  toGlobalSearchResponse,
  vanillaSourcesNeeded,
} from "./backend/globalSearch";
import { BackendCommandError } from "./backend/client";
import {
  buildCompatCheckArgs,
  compatAnalysisCacheFileName,
  createCompatProgressListener,
  emptyPackCollisions,
} from "./backend/compatCheck";
import { buildOptimizerLaunchLog } from "./workshopModOptimizer/logFormat";
import type { WorkshopModOptimizer } from "./workshopModOptimizer/optimizer";
import { packHasOptimizableVisuals } from "./workshopModOptimizer/packInspection";
import {
  type CustomFolderStaging,
  comparableDirectory,
  selectCustomFolderStaging,
} from "./workshopModOptimizer/stagingSelection";
import {
  type BackgroundModsPayload,
  getOptimizerBackground,
  initOptimizerBackground,
  setOptimizerForegroundRun,
  optimizerGameChanged,
  optimizerPackChanged,
  updateOptimizerBackground,
} from "./workshopModOptimizer/backgroundRuntime";
import {
  createWorkshopModOptimizer,
  getWorkshopOptimizerCache,
  removeLegacyOptimizerCacheOnce,
} from "./workshopModOptimizer/runtime";
import { computeGameIdentity } from "./workshopModOptimizer/packInspection";
import { formatSavedBytes, totalOptimizations } from "./workshopModOptimizer/summary";
import { type OptimizerRunReport, buildOptimizerRunReport } from "./workshopModOptimizer/runReport";
import { loadOptimizerRunReport, saveOptimizerRunReport } from "./workshopModOptimizer/runReportStore";
import { formatHousekeepingLine } from "./workshopModOptimizer/cache";
import { scheduleStartupHousekeeping } from "./workshopModOptimizer/housekeepingSchedule";
import { findGameProcessIds, isWindowsProcessRunning, terminateGameProcess } from "./utility/gameProcess";
import { packFileContains } from "./utility/packSearch";
import steamCollectionScript from "./utility/steamCollectionScript";
import {
  analyzeCompressionPacks,
  compressAnalyzedPack,
  type CompressionAnalysisProgress,
  type CompressionAnalysisRequest,
  type CompressionAnalysisResult,
  type CompressPackRequest,
  type CompressPackResponse,
} from "./compressionAnalysis";
import hash from "object-hash";
import { Md10K } from "react-icons/md";
import { join } from "path";
import { createLatestWinsQueue } from "./utility/latestWinsQueue";
import { ensureLegacyWorkshopPack, isLegacyWorkshopBin } from "./utility/legacyWorkshopPack";

declare const VIEWER_WEBPACK_ENTRY: string;
declare const VIEWER_PRELOAD_WEBPACK_ENTRY: string;
declare const SKILLS_WEBPACK_ENTRY: string;
declare const SKILLS_PRELOAD_WEBPACK_ENTRY: string;
declare const TECH_TREES_WEBPACK_ENTRY: string;
declare const TECH_TREES_PRELOAD_WEBPACK_ENTRY: string;
const normalizeGeneratedPrefix = (prefix: string) => prefix.trim().replace(/_+$/, "");
const appendScopedTechNodeHash = (nodeKey: string, campaignKey?: string | null, factionKey?: string | null) => {
  const normalizedCampaignKey = campaignKey?.trim() || "";
  const normalizedFactionKey = factionKey?.trim() || "";
  if (!normalizedCampaignKey && !normalizedFactionKey) return nodeKey;
  const scopeSource = JSON.stringify([normalizedCampaignKey, normalizedFactionKey]);
  const scopeHash = createHash("sha256").update(scopeSource).digest().subarray(0, 8).toString("base64url");
  return nodeKey.endsWith("_") ? `${nodeKey}${scopeHash}` : `${nodeKey}_${scopeHash}`;
};
const appendScopedSkillNodeHash = (nodeKey: string, campaignKey?: string, factionKey?: string, subculture?: string) => {
  const scopeSource = `${campaignKey || ""}${factionKey || ""}${subculture || ""}`.trim();
  if (!scopeSource) return nodeKey;
  const scopeHash = createHash("sha256").update(scopeSource).digest().subarray(0, 8).toString("base64url");
  return nodeKey.endsWith("_") ? `${nodeKey}${scopeHash}` : `${nodeKey}_${scopeHash}`;
};
const buildDefaultSkillSetSuffix = (subtype: string) => `skill_set_${subtype}`;
const buildSkillsDataSignature = (mods: Mod[], currentGame: SupportedGames) =>
  JSON.stringify({
    currentGame,
    mods: sortByNameAndLoadOrder(mods).map((mod) => ({
      path: mod.path,
      loadOrder: mod.loadOrder ?? null,
      lastChangedLocal: mod.lastChangedLocal ?? null,
    })),
  });
const resolveSkillGenerationTemplate = (
  template: string,
  variables: { prefix: string; setSuffix: string; timestamp: string; row: string; column: string },
) =>
  template
    .replaceAll("${prefix}", variables.prefix)
    .replaceAll("${xxx}", variables.prefix)
    .replaceAll("${setSuffix}", variables.setSuffix)
    .replaceAll("${yyy}", variables.setSuffix)
    .replaceAll("${timestamp}", variables.timestamp)
    .replaceAll("${row}", variables.row)
    .replaceAll("${r}", variables.row)
    .replaceAll("${column}", variables.column)
    .replaceAll("${c}", variables.column);
const scanRuns = createScanRuns(() => appData.currentGame);
const watcherOwner = createWatcherOwner((set) => {
  const folders = appData.gamesToGameFolderPaths[set.game];
  return (
    appData.currentGame === set.game &&
    folders?.dataFolder === set.dataFolder &&
    folders?.contentFolder === set.contentFolder &&
    JSON.stringify((folders?.customModFolders ?? []).map((folder) => folder.path)) === JSON.stringify(set.customFolders)
  );
});
// Without an error listener chokidar's error event throws, which aborts the pending "add"
// (e.g. EBUSY while Explorer is still copying a pack), so the pack never shows up.
const logWatcherError = (watcherName: string) => (error: unknown) =>
  console.log(`${watcherName} watcher error:`, error);

let workshopCleanupInFlight: Promise<void> | undefined;

const formatWorkshopStagingBytes = (bytes: number) => {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = Math.max(0, bytes);
  let unitIndex = 0;
  while (value >= 1024 && unitIndex < units.length - 1) {
    value /= 1024;
    unitIndex += 1;
  }
  return `${value.toLocaleString(undefined, { maximumFractionDigits: 1 })} ${units[unitIndex]}`;
};

const reportWorkshopCleanupWarning = (message: string, error?: unknown) => {
  if (error === undefined) console.warn(message);
  else console.error(message, error);
  windows.mainWindow?.webContents.send("handleLog", message);
  windows.mainWindow?.webContents.send("addToast", {
    type: "warning",
    messages: [message],
    startTime: Date.now(),
  } as Toast);
};

const reportWorkshopCleanupFailure = (error: unknown) => {
  const detail = error instanceof Error ? error.message : String(error);
  const message = i18n.t("automaticWorkshopStagingCleanupFailed", { error: detail });
  reportWorkshopCleanupWarning(message, error);
};

/** Removes a previous launch's manager-owned staging folder after the game has stopped. */
/** On quit: closes the installed mod watcher set, the saves watcher, the game log list watcher and the open tail. Never rejects. */
export const closeWatchersForQuit = async (): Promise<void> => {
  const set = watcherOwner.take();
  await Promise.allSettled([set ? watcherOwner.close(set) : undefined, closeSavesWatcher(), stopGameLogWatchers()]);
};

export const cleanupWorkshopStagingAfterGameExit = async (): Promise<void> => {
  if (appData.isWH3Running || !appData.workshopStagingCleanupPending || !appData.workshopStagingCleanupGamePath) {
    return;
  }
  if (workshopCleanupInFlight) return workshopCleanupInFlight;

  const gamePath = appData.workshopStagingCleanupGamePath;
  workshopCleanupInFlight = cleanupWorkshopModStaging(gamePath)
    .then(() => {
      appData.workshopStagingCleanupPending = false;
      appData.workshopStagingCleanupGamePath = undefined;
      console.log(`Cleaned ${WORKSHOP_MOD_STAGING_FOLDER} after game exit.`);
    })
    .catch((error) => {
      reportWorkshopCleanupFailure(error);
    })
    .finally(() => {
      workshopCleanupInFlight = undefined;
    });
  return workshopCleanupInFlight;
};

setVanillaDbCacheBuildProgressReporter((progress) => {
  for (const targetWindow of Object.values(windows)) {
    if (targetWindow && !targetWindow.isDestroyed() && !targetWindow.webContents.isDestroyed()) {
      targetWindow.webContents.send("vanillaDbCacheBuildProgress", progress);
    }
  }
});
type VisualsSession = {
  sessionId: string;
  enabledModPaths: string[];
  vanillaCacheSignature: string;
  dbPriorityPackPaths: string[];
  fileSearchPackPaths: string[];
  visualFiles?: VisualsFileResult[];
  visualFilesPromise?: Promise<VisualsFileResult[]>;
  /** Parsed VMD catalogs shared by the Visuals tab preview. */
  variantMeshCatalogs: Map<string, Promise<VariantMeshCatalog>>;
  createdAt: number;
};
type UnitViewerSession = {
  sessionId: string;
  /** The mods the catalog was built for; a model the backend lost is rebuilt from them. */
  enabledMods: Mod[];
  assetPackPaths: string[];
  assetCache: Map<string, { buffer: Buffer; mimeType: string; bytes: number; resolvedPath: string }>;
  assetCacheBytes: number;
  /** Reads in flight, so an image requested twice before it lands is read once. */
  pendingAssets: Map<string, Promise<AssetBytes | undefined>>;
  /** A batch read in flight, which single asset requests wait behind rather than race. */
  pendingPrewarm?: Promise<unknown>;
  /** Parsed VMD catalogs, shared by animation/export requests for this unit-viewer session. */
  variantMeshCatalogs: Map<string, Promise<VariantMeshCatalog>>;
  createdAt: number;
};
const unitViewerSessions = new Map<string, UnitViewerSession>();
const UNIT_VIEWER_ASSET_CACHE_MAX_BYTES = 64 * 1024 * 1024;

const getDefaultTableVersionsForGame = async (game: SupportedGames = appData.currentGame) => {
  const commands = schemaNative.commands();
  const versions = commands
    ? ((await schemaNative.defaultTableVersions(game, commands))?.versions as Record<string, number> | undefined)
    : await getDefaultTableVersionsTs();
  if (appData.currentGame !== game) throw new Error("The game changed while reading default table versions.");
  return versions;
};

const getSchemaPayloadForGame = async (game: SupportedGames) => {
  const commands = schemaNative.commands();
  if (commands) return commands.schemaDbVersions({ game, schemaPath: getSchemaFilePath(game) });
  return {
    versions: DBNameToDBVersions[game],
    thatReference: gameToDBFieldsThatReference[game],
    references: gameToReferences[game],
  };
};
/** The Buildings model in the backend: what main needs to ask it again and to serve its icons (S3d-2). */
type BuildingsHandle = {
  key: string;
  signature: string;
  iconGeneration: number;
  degraded: DegradedState;
  /** Runtime URLs for the extended map's diplomacy controls. */
  diplomacyIconUrls: EsfMapDiplomacyIconUrls;
};
let buildingsHandle: BuildingsHandle | undefined;
/** Reads a campaign `.save`/`.esf` into extended map JSON for the map panel. */
const readSaveForMap = async (filePath: string) => {
  // The map tab loads the map (and so the Buildings model) before it can import, so the model is normally there.
  let resourceBySlotTemplate: Record<string, string> | undefined;
  if (buildingsHandle) {
    try {
      const { resources } = await createMainCommands().buildingsSlotTemplateResources({
        signature: buildingsHandle.signature,
      });
      resourceBySlotTemplate = slotTemplateResourceMap(resources);
    } catch (error) {
      console.log("readSaveForMap: buildings slot templates unavailable:", error);
    }
  }
  const saved = await readCampaignSaveMap(filePath, resourceBySlotTemplate);
  return { success: true, text: saved.text, filePath, campaignKey: saved.campaignKey, warnings: saved.warnings };
};

const visualsSessions = new Map<string, VisualsSession>();
const visualsPackIndexes = new Map<string, { size: number; mtimeMs: number; pack: Pack }>();

const getVisualsPackIdentity = async (packPath: string): Promise<VisualsPackCacheIdentity | undefined> => {
  try {
    const stat = await fs.promises.stat(packPath);
    return { packPath, size: stat.size, mtimeMs: stat.mtimeMs };
  } catch {
    return undefined;
  }
};

const getVisualsVanillaSignature = async (
  game: SupportedGames,
  dbPackPath: string,
): Promise<{ signature: string; signatureInputs: VisualsVanillaSignatureInputs }> => {
  const identity = await getVisualsPackIdentity(dbPackPath);
  const signatureInputs: VisualsVanillaSignatureInputs = {
    feature: 1,
    game,
    schema: getVisualsSchemaHash(game),
    identities: [[nodePath.resolve(dbPackPath), identity?.size ?? -1, identity?.mtimeMs ?? -1]],
  };
  return {
    signature: createHash("sha256").update(JSON.stringify(signatureInputs)).digest("hex"),
    signatureInputs,
  };
};

const getVisualsSchemaHash = (game: SupportedGames): string | undefined => {
  try {
    const schemaPath = nodePath.join(__dirname, `../schema/${getSchemaFileName(game)}`);
    return createHash("sha1").update(fs.readFileSync(schemaPath)).digest("hex");
  } catch (error) {
    console.error("Failed to identify the schema for the Visuals cache:", error);
    return undefined;
  }
};

const dbDuplicationCancelStateByWebContentsId = new Map<number, { canceled: boolean }>();
const compressionAnalysisCancelStateByWebContentsId = new Map<number, { canceled: boolean }>();
const compressionPackPathsInProgress = new Set<string>();
interface ActiveWorkshopStagingRun {
  runId: string;
  senderId: number;
  controller: AbortController;
  /** Aborted by "Launch without optimizing"; staging carries on without the optimizer. */
  skipOptimizationController: AbortController;
  canceled: boolean;
  lastProgress: WorkshopStagingProgress;
}
/** Set while a user-started "Optimize now" run reports through the launch progress card. */
let foregroundOptimizerStatus:
  | ((status: import("./workshopModOptimizer/background").BackgroundStatus) => void)
  | undefined;
let activeWorkshopStagingRun: ActiveWorkshopStagingRun | undefined;
interface GlobalSearchRunState {
  canceled: boolean;
  /** The `global_search` request id the backend run is cancelled by. */
  requestId: string;
  done?: Promise<GlobalSearchResponse>;
}
const globalSearchCancelStateByWebContentsId = new Map<number, GlobalSearchRunState>();
/** Stops one search: the flag stops the preparation, the request id cancels the Rust run (a no-op before it starts). */
const cancelGlobalSearchRun = (state: GlobalSearchRunState) => {
  state.canceled = true;
  try {
    getMainBackend().cancel(state.requestId);
  } catch {
    // No addon: nothing is running.
  }
};

const workshopStagingProgressChannel = "workshopModStagingProgress";
/** The savings line of the latest launch that optimized mods, kept for the options drawer. */
let lastOptimizerRunText: string | undefined;
/** The per-mod results of the latest "Optimize mods" launch; also kept in userData for the next start. */
let lastOptimizerRunReport: OptimizerRunReport | undefined;

const sendWorkshopStagingProgress = (sender: Electron.WebContents, progress: WorkshopModStagingProgressEvent): void => {
  if (sender.isDestroyed()) return;
  try {
    sender.send(workshopStagingProgressChannel, progress);
  } catch {
    // The renderer may close between the destroyed check and send.
  }
};
/** Serializes the handoff between overlapping invocations from one viewer sender. */
const globalSearchStartLockByWebContentsId = new Map<number, Promise<void>>();
const decodePackedFileText = (packedFile: PackedFile) => {
  if (packedFile.text != null) return packedFile.text;
  if (!packedFile.buffer) return undefined;
  const buffer = packedFile.buffer;
  if (buffer.length >= 2 && buffer.subarray(0, 2).toString("hex") === "fffe") {
    return buffer.subarray(2).toString("utf16le");
  }
  if (buffer.length >= 3 && buffer.subarray(0, 3).toString("hex") === "efbbbf") {
    return buffer.subarray(3).toString("utf8");
  }
  return buffer.toString("utf8");
};
const decodePackedAssetText = (buffer: Buffer) => {
  if (buffer.length >= 2 && buffer.subarray(0, 2).toString("hex") === "fffe") {
    return buffer.subarray(2).toString("utf16le");
  }
  if (buffer.length >= 3 && buffer.subarray(0, 3).toString("hex") === "efbbbf") {
    return buffer.subarray(3).toString("utf8");
  }
  return buffer.toString("utf8");
};
const findPackedFileCaseInsensitive = (pack: Pack, fileName: string) => {
  const normalizedTarget = normalizePackFilePathKey(fileName);
  const exactIndex = bs(pack.packedFiles, fileName, (a: PackedFile, b: string) => comparePackedFileNames(a.name, b));
  if (exactIndex >= 0) return pack.packedFiles[exactIndex];
  return pack.packedFiles.find((packedFile) => normalizePackFilePathKey(packedFile.name) === normalizedTarget);
};
const findPackedFileInList = (packedFiles: PackedFile[], fileName: string) => {
  const normalizedTarget = normalizePackFilePathKey(fileName);
  return packedFiles.find((packedFile) => normalizePackFilePathKey(packedFile.name) === normalizedTarget);
};
const getPackedFileImageData = (buffer: Buffer, fileName: string): { buffer: Buffer; mimeType?: string } => {
  if (isDdsPackedFilePath(fileName)) {
    return { buffer: encodeDdsAsPng(buffer), mimeType: "image/png" };
  }
  return { buffer, mimeType: getPackedFileMimeType(fileName) };
};
const getOrLoadPackFromAppData = async (packPath: string) => {
  let stat: { size: number; mtimeMs: number } | undefined;
  try {
    stat = await fs.promises.stat(packPath);
  } catch {
    // Let readPack or the retained pack provide the existing failure behavior below.
  }
  const retainedVisualsIndex = visualsPackIndexes.get(packPath);
  if (stat && retainedVisualsIndex?.size === stat.size && retainedVisualsIndex.mtimeMs === stat.mtimeMs) {
    return retainedVisualsIndex.pack;
  }
  const pack = appData.packsData.find((existingPack) => existingPack.path === packPath);
  if (pack) {
    const isPlaceholderIndex =
      pack.packedFiles.length > 0 && pack.packedFiles.every((file) => file.file_size === 0 && file.start_pos === 0);
    if (stat && pack.size === stat.size && pack.lastChangedLocal === stat.mtimeMs && !isPlaceholderIndex) {
      return pack;
    }
    if (stat) {
      // Do not merge a changed index into a retained parsed pack: appendPacksData intentionally only
      // merges parsed files. The fresh index is sufficient for this Visuals request and avoids stale
      // search/open results until the normal mod refresh replaces the retained pack.
      const freshPack = await readPack(packPath, { skipParsingTables: true });
      visualsPackIndexes.set(packPath, { size: stat.size, mtimeMs: stat.mtimeMs, pack: freshPack });
      return freshPack;
    }
    return pack;
  }
  const newPack = await readPack(packPath, { skipParsingTables: true });
  if (stat) {
    visualsPackIndexes.set(packPath, { size: stat.size, mtimeMs: stat.mtimeMs, pack: newPack });
  }
  appendPacksData(newPack);
  return appData.packsData.find((existingPack) => existingPack.path === packPath);
};
const getVisualsFilesForSession = async (session: VisualsSession): Promise<VisualsFileResult[]> => {
  if (session.visualFiles) return session.visualFiles;
  if (session.visualFilesPromise) return session.visualFilesPromise;

  session.visualFilesPromise = (async () => {
    const vanillaCache =
      (await loadVanillaVisualsCache(app.getPath("userData"), session.vanillaCacheSignature)) ??
      createEmptyVisualsDataCache();
    const userDataPath = app.getPath("userData");
    const modSegments: VisualsModSegments = {
      ...(await loadVisualsModSegments(userDataPath, session.enabledModPaths)),
    };
    const modPathKeys = new Set(session.enabledModPaths.map(visualsModSegmentKey));
    const contributions: VisualsFileResult[][] = [];
    let didChangeVanillaCache = false;
    let didChangeModSegments = false;
    const dirtyModPackPaths = new Set<string>();
    for (const packPath of session.fileSearchPackPaths) {
      const identity = await getVisualsPackIdentity(packPath);
      if (!identity) continue;
      const isMod = modPathKeys.has(visualsModSegmentKey(packPath));
      let entry = isMod
        ? getCurrentVisualsModSegment(modSegments, identity)
        : getCurrentVisualsPackCacheEntry(vanillaCache, identity);
      if (!entry?.files) {
        const pack = await getOrLoadPackFromAppData(packPath);
        if (!pack) continue;
        entry = isMod
          ? getOrCreateVisualsModSegment(modSegments, identity)
          : getOrCreateVisualsPackCacheEntry(vanillaCache, identity);
        entry.files = getVisualsFilesFromNames(pack.packedFiles.map((file) => file.name));
        if (isMod) {
          didChangeModSegments = true;
          dirtyModPackPaths.add(packPath);
        } else didChangeVanillaCache = true;
      }
      if (isMod) {
        (entry as VisualsModSegment).lastUsedMs = Date.now();
        didChangeModSegments = true;
      }
      contributions.push(entry.files);
    }
    if (didChangeVanillaCache) {
      await saveVanillaVisualsCache(app.getPath("userData"), session.vanillaCacheSignature, vanillaCache);
    }
    if (didChangeModSegments) {
      await saveVisualsModSegments(userDataPath, modSegments, [...dirtyModPackPaths]);
    }
    const files = mergeVisualsFileContributions(contributions);
    session.visualFiles = files;
    return files;
  })();

  try {
    return await session.visualFilesPromise;
  } finally {
    session.visualFilesPromise = undefined;
  }
};
const resolveVisualsFileInSession = async (
  session: VisualsSession,
  fileName: string,
  options?: {
    variantMeshDefinitionFallback?: boolean;
    preferredPackPath?: string;
    packCache?: Map<string, Pack | undefined>;
  },
) => {
  let requestedPath = normalizePackFilePath(fileName);
  if (!requestedPath) return undefined;
  if (options?.variantMeshDefinitionFallback) {
    const lowerRequested = requestedPath.toLowerCase();
    const hasNonVariantMeshDefinitionExtension =
      /\.[a-z0-9_]+$/i.test(lowerRequested) && !lowerRequested.endsWith(".variantmeshdefinition");
    if (!hasNonVariantMeshDefinitionExtension) {
      requestedPath = toVariantMeshDefinitionPath(requestedPath);
    }
  }
  if (!requestedPath) return undefined;
  const preferredPackPath = options?.preferredPackPath;
  const searchPackPaths = [...session.fileSearchPackPaths].toReversed();
  const prioritizedPackPaths =
    preferredPackPath && searchPackPaths.includes(preferredPackPath)
      ? [preferredPackPath, ...searchPackPaths.filter((packPath) => packPath !== preferredPackPath)]
      : searchPackPaths;
  for (const packPath of prioritizedPackPaths) {
    let pack: Pack | undefined;
    if (options?.packCache?.has(packPath)) {
      pack = options.packCache.get(packPath);
    } else {
      pack = await getOrLoadPackFromAppData(packPath);
      options?.packCache?.set(packPath, pack);
    }
    if (!pack) continue;
    const matchedFile = findPackedFileCaseInsensitive(pack, requestedPath);
    if (!matchedFile) continue;
    return {
      requestedPath,
      pack,
      packPath,
      fileName: matchedFile.name,
    };
  }
  return {
    requestedPath,
  };
};
/** Longest edge of a Visuals DDS hover preview; the smallest stored mip at least this large is served. */
const VISUALS_DDS_PREVIEW_EDGE = 512;
const VISUALS_DDS_PREVIEW_CACHE_LIMIT = 48;
/** Hover previews keyed by session, preferred pack and path; insertion order doubles as LRU order. */
const visualsDdsPreviews = new Map<string, Promise<AssetBytes | undefined>>();
/**
 * A DDS referenced from Visuals source, decoded from a stored mip near the preview size so hovering a
 * 4K texture does not decode the full surface.
 */
const getVisualsDdsPreview = (sessionId: string, assetPath: string, preferredPackPath?: string) => {
  const key = `${sessionId}|${preferredPackPath ?? ""}|${normalizePackFilePath(assetPath).toLowerCase()}`;
  const cached = visualsDdsPreviews.get(key);
  if (cached) {
    visualsDdsPreviews.delete(key);
    visualsDdsPreviews.set(key, cached);
    return cached;
  }
  const load = (async (): Promise<AssetBytes | undefined> => {
    const session = visualsSessions.get(sessionId);
    if (!session) return undefined;
    const resolved = await resolveVisualsFileInSession(session, assetPath, { preferredPackPath });
    if (!resolved?.pack || !resolved.fileName) return undefined;
    await readFromExistingPack(resolved.pack, { filesToRead: [resolved.fileName], skipParsingTables: true });
    const buffer = findPackedFileCaseInsensitive(resolved.pack, resolved.fileName)?.buffer;
    if (!buffer) return undefined;
    const mips = inspectDdsLayout(buffer).mips.filter((mip) => mip.present);
    const mip =
      mips.findLast((candidate) => Math.max(candidate.width, candidate.height) >= VISUALS_DDS_PREVIEW_EDGE) ?? mips[0];
    return { buffer: encodeDdsMipAsPng(buffer, mip?.level ?? 0).png, mimeType: "image/png" };
  })().catch((error) => {
    visualsDdsPreviews.delete(key);
    console.error("Failed to build Visuals DDS preview:", assetPath, error);
    return undefined;
  });
  visualsDdsPreviews.set(key, load);
  while (visualsDdsPreviews.size > VISUALS_DDS_PREVIEW_CACHE_LIMIT) {
    visualsDdsPreviews.delete(visualsDdsPreviews.keys().next().value!);
  }
  return load;
};
const sendAssetEditorOpenRequest = async (args: {
  packPathOnDisk: string;
  path: string;
  openInExistingKitbashTab: boolean;
}) => {
  const pipePath = "\\\\.\\pipe\\TheAssetEditor.Ipc";
  const connectionTimeoutMs = 5000;
  const responseTimeoutMs = 60000;
  return new Promise<{ ok?: boolean; error?: string; normalizedPath?: string }>((resolve, reject) => {
    const socket = net.connect(pipePath);
    socket.setEncoding("utf8");
    let buffer = "";
    let settled = false;
    let timeout: ReturnType<typeof setTimeout>;
    const finish = (fn: () => void) => {
      if (settled) return;
      settled = true;
      clearTimeout(timeout);
      try {
        fn();
      } finally {
        socket.removeAllListeners();
        socket.end();
        socket.destroy();
      }
    };
    timeout = setTimeout(() => {
      finish(() => reject(new Error(`Timed out connecting to AssetEditor IPC pipe ${pipePath}`)));
    }, connectionTimeoutMs);
    socket.on("connect", () => {
      clearTimeout(timeout);
      timeout = setTimeout(() => {
        finish(() => reject(new Error("AssetEditor accepted the request but did not respond within 60 seconds")));
      }, responseTimeoutMs);
      const request = {
        action: "open",
        path: args.path,
        bringToFront: true,
        openInExistingKitbashTab: args.openInExistingKitbashTab,
        packPathOnDisk: args.packPathOnDisk,
      };
      const requestAsJSON = JSON.stringify(request);
      console.log("sending asset editor request:", requestAsJSON);
      socket.write(`${requestAsJSON}\n`);
    });
    socket.on("data", (chunk: string) => {
      if (settled) return;
      buffer += chunk;
      const newlineIndex = buffer.indexOf("\n");
      if (newlineIndex === -1) return;
      const line = buffer.slice(0, newlineIndex).trim();
      finish(() => {
        if (!line) {
          reject(new Error("AssetEditor IPC returned an empty response"));
          return;
        }
        try {
          resolve(JSON.parse(line) as { ok?: boolean; error?: string; normalizedPath?: string });
        } catch (error) {
          reject(
            new Error(
              `Failed to parse AssetEditor IPC response: ${error instanceof Error ? error.message : String(error)}`,
            ),
          );
        }
      });
    });
    socket.on("error", (error) => {
      finish(() => {
        reject(
          Object.assign(new Error(`Failed to connect to ${pipePath}: ${error.message}`), {
            code: (error as NodeJS.ErrnoException).code,
          }),
        );
      });
    });
    socket.on("close", () => {
      if (settled) return;
      finish(() => {
        reject(new Error("AssetEditor IPC connection closed before a response was received"));
      });
    });
  });
};

const getVanillaLocalisationPackPaths = (dataFolder: string) =>
  getVanillaLocalisationPackPathsFor(
    appData.allVanillaPackNames,
    appData.currentLanguage,
    dataFolder,
    appData.isUsingEnglishLocalizations,
  );

export const registerIpcMainListeners = (mainWindow: Electron.CrossProcessExports.BrowserWindow, isDev: boolean) => {
  const log = (msg: string) => {
    mainWindow?.webContents.send("handleLog", msg);
    console.log(msg);
  };
  // Hover prefetches build whole trees on the main thread, so only the newest waits behind the one running.
  const prefetchSkillsQueue = createLatestWinsQueue(
    async ({ subtype, subtypeIndex }: { subtype: string; subtypeIndex: number }) =>
      requestSkillsTreeJson(subtype, subtypeIndex),
  );
  let vanillaCompressionCsv: string | undefined;
  let vanillaCompressionCsvLoaded = false;
  const getVanillaCompressionCsv = (): string | undefined => {
    if (vanillaCompressionCsvLoaded) return vanillaCompressionCsv;
    const candidates = [
      nodePath.resolve(process.cwd(), "scripts/out/vanilla-pack-compression-by-extension.csv"),
      nodePath.resolve(__dirname, "../scripts/out/vanilla-pack-compression-by-extension.csv"),
      nodePath.resolve(__dirname, "../../scripts/out/vanilla-pack-compression-by-extension.csv"),
      typeof process.resourcesPath === "string"
        ? nodePath.join(process.resourcesPath, "scripts/out/vanilla-pack-compression-by-extension.csv")
        : undefined,
    ].filter((candidate): candidate is string => !!candidate);
    for (const candidate of candidates) {
      try {
        vanillaCompressionCsv = fs.readFileSync(candidate, "utf8");
        vanillaCompressionCsvLoaded = true;
        return vanillaCompressionCsv;
      } catch {
        // Try the next development/packaged location.
      }
    }
    // Cache the miss too; a packaged resource cannot appear while this process is running.
    vanillaCompressionCsvLoaded = true;
    return undefined;
  };
  const checkWorkshopStagingCleanupOnStartup = async (
    config: Pick<ConfigForRenderer, "currentGame" | "cleanUpWorkshopModStagingAfterGameExit" | "appFolderPaths">,
  ) => {
    const gamePath = config.appFolderPaths.gamePath;
    if (!config.cleanUpWorkshopModStagingAfterGameExit || !gamePath) {
      appData.workshopStagingCleanupPending = false;
      appData.workshopStagingCleanupGamePath = undefined;
      return;
    }

    try {
      const processIds = await findGameProcessIds(gameToProcessName[config.currentGame]);
      appData.workshopStagingCleanupGamePath = gamePath;
      if (processIds.length > 0) {
        appData.workshopStagingCleanupPending = true;
        log("Workshop staging cleanup is waiting for the running game to exit.");
        return;
      }

      appData.workshopStagingCleanupPending = true;
      await cleanupWorkshopStagingAfterGameExit();
    } catch (error) {
      reportWorkshopCleanupFailure(error);
    }
  };
  const packPathKey = (packPath: string) =>
    packPath.startsWith("memory://") ? packPath.toLowerCase() : nodePath.resolve(packPath).toLowerCase();
  const physicalPackPathKey = async (packPath: string) => {
    try {
      return packPathKey(await fs.promises.realpath(packPath));
    } catch {
      return packPathKey(packPath);
    }
  };
  const recentProgrammaticPackWrites = new Map<string, { size: number; mtimeMs: number; expiresAt: number }>();
  const rememberProgrammaticPackWrite = async (packPath: string) => {
    try {
      const stat = await fs.promises.stat(packPath);
      recentProgrammaticPackWrites.set(await physicalPackPathKey(packPath), {
        size: stat.size,
        mtimeMs: stat.mtimeMs,
        expiresAt: Date.now() + 30_000,
      });
    } catch {
      // A write that could not be statted is handled as an ordinary disk change if a watcher sees it.
    }
  };
  const isRecentProgrammaticPackWrite = async (packPath: string) => {
    const key = await physicalPackPathKey(packPath);
    const expected = recentProgrammaticPackWrites.get(key);
    if (!expected) return false;
    if (Date.now() > expected.expiresAt) {
      recentProgrammaticPackWrites.delete(key);
      return false;
    }
    try {
      const stat = await fs.promises.stat(packPath);
      if (stat.size === expected.size && stat.mtimeMs === expected.mtimeMs) return true;
    } catch {
      // A deleted or replaced file is an external change from the viewer's perspective.
    }
    recentProgrammaticPackWrites.delete(key);
    return false;
  };
  const findPackByPath = (packPath: string) =>
    appData.packsData.find((pack) => pack.path === packPath || packPathKey(pack.path) === packPathKey(packPath));
  const broadcastPackStagingState = (packPath: string) => {
    const unsavedFiles = appData.unsavedPacksData[packPath] ?? [];
    const deletedFilePaths = appData.deletedPackFilePaths[packPath] ?? [];
    mainWindow?.webContents.send("setUnsavedPacksData", packPath, unsavedFiles);
    mainWindow?.webContents.send("setDeletedPackFilePaths", packPath, deletedFilePaths);
    windows.viewerWindow?.webContents.send("setUnsavedPacksData", packPath, unsavedFiles);
    windows.viewerWindow?.webContents.send("setDeletedPackFilePaths", packPath, deletedFilePaths);
  };
  const broadcastSavedPackData = (packPath: string, savedFileData: PackedFile[], deletedFilePaths: string[]) => {
    const payload: ApplySavedPackDataPayload = { packPath, savedFileData, deletedFilePaths };
    mainWindow?.webContents.send("applySavedPackData", payload);
    windows.viewerWindow?.webContents.send("applySavedPackData", payload);
  };
  const clearDeletedPackFilePath = (packPath: string, filePath: string) => {
    const deletedFilePaths = appData.deletedPackFilePaths[packPath];
    if (!deletedFilePaths?.length) return;

    const fileKey = normalizePackFilePathKey(filePath);
    const remainingPaths = deletedFilePaths.filter((deletedPath) => normalizePackFilePathKey(deletedPath) !== fileKey);
    if (remainingPaths.length > 0) appData.deletedPackFilePaths[packPath] = remainingPaths;
    else delete appData.deletedPackFilePaths[packPath];
  };
  const stagePackOperations = async (
    packPath: string,
    operations: PackStageOperation[],
    snapshotFiles: PackedFile[] = [],
    rebaseSource = false,
  ) => {
    const game = appData.currentGame;
    const state = await createMainCommands().packStage({
      path: packPath,
      game,
      schemaPath: getSchemaFilePath(game),
      ...(rebaseSource ? { rebaseSource: true } : {}),
      operations,
    });
    const upsertKeys = new Set(state.upserts.map((file) => normalizePackFilePathKey(file.name)));
    const snapshotsByKey = new Map(
      (appData.unsavedPacksData[packPath] ?? [])
        .filter((file) => upsertKeys.has(normalizePackFilePathKey(file.name)))
        .map((file) => [normalizePackFilePathKey(file.name), file] as const),
    );
    for (const file of snapshotFiles) {
      const key = normalizePackFilePathKey(file.name);
      if (upsertKeys.has(key)) snapshotsByKey.set(key, file);
    }
    const unsavedFiles = state.upserts.map((stagedFile) => {
      const snapshot = snapshotsByKey.get(normalizePackFilePathKey(stagedFile.name));
      return {
        ...(snapshot ?? { name: stagedFile.name, start_pos: -1, is_compressed: false }),
        name: stagedFile.name,
        file_size: stagedFile.size,
      } as PackedFile;
    });
    if (unsavedFiles.length) appData.unsavedPacksData[packPath] = unsavedFiles;
    else delete appData.unsavedPacksData[packPath];
    if (state.deleted.length) appData.deletedPackFilePaths[packPath] = state.deleted;
    else delete appData.deletedPackFilePaths[packPath];
    broadcastPackStagingState(packPath);
    return state;
  };
  const getPackNameForLoadOrderRules = (packPath: string, fallbackPackName?: string) => {
    const mod = appData.allMods.find((candidate) => packPathKey(candidate.path) === packPathKey(packPath));
    return mod?.name ?? findPackByPath(packPath)?.name ?? fallbackPackName;
  };
  const publishModLoadOrderRules = () => {
    refreshMainLoadOrderRules();
    mainWindow?.webContents.send("setModLoadOrderRules", appData.modLoadOrderRules);
  };
  const updateSavedPackLoadOrderRules = (
    packPath: string,
    unsavedFiles: PackedFile[],
    deletedFilePaths: string[],
    fallbackPackName?: string,
  ) => {
    const savedRulesFile = unsavedFiles.find((file) => isLoadOrderRulesPackedFilePath(file.name));
    const deletedRulesFile = deletedFilePaths.some((filePath) => isLoadOrderRulesPackedFilePath(filePath));
    if (!savedRulesFile && !deletedRulesFile) return;

    const packName = getPackNameForLoadOrderRules(packPath, fallbackPackName);
    if (!packName) return;

    let rules: LoadOrderRule[] = [];
    if (savedRulesFile && !deletedRulesFile) {
      const text = savedRulesFile.text ?? (savedRulesFile.buffer ? decodePackedTextBuffer(savedRulesFile.buffer) : "");
      const parsed = parseLoadOrderRulesFile(text, packName);
      if (parsed.errors.length > 0) {
        console.log(`saved load order rules in ${packName} have ${parsed.errors.length} bad line(s):`, parsed.errors);
      }
      rules = parsed.rules;
    }

    appData.modLoadOrderRules = replaceModLoadOrderRules(appData.modLoadOrderRules, packName, rules);
    publishModLoadOrderRules();
  };
  const materializePackedFileForStaging = async (
    sourcePackPath: string,
    filePath: string,
    destinationFilePath: string,
  ): Promise<PackedFile> => {
    const normalizedFilePath = normalizePackFilePath(filePath);
    const normalizedDestinationFilePath = normalizePackFilePath(destinationFilePath);
    const isMemoryPack = sourcePackPath.startsWith("memory://");
    const sourcePackedFile = isMemoryPack
      ? (findPackedFileInList(appData.unsavedPacksData[sourcePackPath] ?? [], normalizedFilePath) ??
        findPackedFileInList(findPackByPath(sourcePackPath)?.packedFiles ?? [], normalizedFilePath))
      : undefined;
    let sourceBuffer: Buffer | undefined;
    // The native overlay is authoritative for staged DB bytes (including I64 cells), so copy from
    // it before consulting any compatibility snapshot retained by the main process.
    const readSource = (path: string) =>
      createMainCommands().packReadFile({
        path,
        game: appData.currentGame,
        fileName: normalizedFilePath,
        wantBytes: true,
      });
    let nativeFile = await readSource(sourcePackPath);
    if (nativeFile.bytesBase64 == null && !isMemoryPack) {
      const vanillaSourcePath = await resolveVanillaViewerFilePackPath(sourcePackPath, normalizedFilePath);
      if (vanillaSourcePath !== sourcePackPath) nativeFile = await readSource(vanillaSourcePath);
    }
    if (nativeFile.bytesBase64 != null) sourceBuffer = Buffer.from(nativeFile.bytesBase64, "base64");
    sourceBuffer ??= sourcePackedFile?.buffer;
    if (isMemoryPack && !sourceBuffer && sourcePackedFile?.text != null)
      sourceBuffer = Buffer.from(sourcePackedFile.text, "utf8");
    if (isMemoryPack && !sourceBuffer && sourcePackedFile?.schemaFields && sourcePackedFile.tableSchema) {
      sourceBuffer = serializePackFileDataToBuffer({
        name: sourcePackedFile.name,
        schemaFields: sourcePackedFile.schemaFields,
        tableSchema: sourcePackedFile.tableSchema,
        version: sourcePackedFile.version,
      });
    }

    if (!sourceBuffer) {
      if (isMemoryPack) throw new Error(`The source file "${normalizedFilePath}" has no saved payload`);
      throw new Error(`Could not read "${normalizedFilePath}" from the source pack`);
    }

    const copiedFile: PackedFile = {
      ...(sourcePackedFile ?? { name: normalizedFilePath, is_compressed: false }),
      name: normalizedDestinationFilePath,
      file_size: sourceBuffer.length,
      start_pos: -1,
      is_compressed: false,
      buffer: sourceBuffer,
    };
    if (
      getPackedFileViewerKind(normalizedDestinationFilePath) === "text" ||
      normalizedDestinationFilePath.toLowerCase().startsWith("whmmflows\\")
    ) {
      copiedFile.text = decodePackedFileText(copiedFile);
    }
    return copiedFile;
  };
  const tempModDatas: ModData[] = [];
  const sendModData = debounce(() => {
    mainWindow?.webContents.send("setModData", [...tempModDatas]);
    tempModDatas.splice(0, tempModDatas.length);
  }, 200);
  /** Reads icon bytes out of the packs the backend named and registers them for the asset protocol. */
  const readIconLoadsFromPacks = async (loads: IconLoad[], game: SupportedGames = appData.currentGame) => {
    if (loads.length === 0) return undefined;
    const loaded: Record<string, AssetBytes> = {};
    for (const { packPath, paths } of groupIconLoadsByPack(loads)) {
      const [pack] = await getIconPacks([packPath], game);
      if (!pack) continue;
      // Pack entries are named lower case with `\`; a table row can spell the path with capitals or `/`, which the
      // pack lookup (exact) misses, so the normalised name is tried first and the path as given after.
      const byKey = new Map(paths.map((iconPath) => [iconPath.replaceAll("/", "\\").toLowerCase(), iconPath]));
      const found = await loadIconsFromPacks([pack], [...byKey.keys()], game);
      for (const [key, iconPath] of byKey) if (found[key]) loaded[iconPath] = found[key];
      const stillMissing = paths.filter((iconPath) => !loaded[iconPath]);
      if (stillMissing.length > 0) Object.assign(loaded, await loadIconsFromPacks([pack], stillMissing, game));
    }
    return registerIconAssets(loaded);
  };
  /** Icons a query found for the first time are read before its result reaches a window. */
  const absorbPendingSkillsIcons = async (handle: NonNullable<typeof appData.skillsData>) => {
    const { pendingIcons } = await createMainCommands().skillsQuery({
      signature: handle.signature,
      kind: "pendingIcons",
    });
    const generation = await readIconLoadsFromPacks(pendingIcons ?? [], handle.game).catch((error) => {
      console.warn("Could not load pending skills icons:", error);
      return undefined;
    });
    if (generation) handle.iconGeneration = generation;
  };
  /** A query and the icon read after it run together, so one query never reads the icons another one found. */
  let skillsModelChain: Promise<unknown> = Promise.resolve();
  const dropGoneSkillsHandle = (handle: NonNullable<typeof appData.skillsData>) => {
    if (appData.skillsData === handle) {
      appData.skillsData = undefined;
      appData.lastSkillsDataSignature = undefined;
    }
  };
  const runSkillsModelCall = <T>(call: (handle: NonNullable<typeof appData.skillsData>) => Promise<T>) => {
    const run = skillsModelChain.then(async (): Promise<T | undefined> => {
      const handle = appData.skillsData;
      if (!handle) return undefined;
      try {
        return await call(handle);
      } catch (error) {
        if (isSkillsModelGone(error)) {
          dropGoneSkillsHandle(handle);
          return undefined;
        }
        if (backendErrorCode(error) === "INVALID_ARGS") return undefined;
        throw error;
      }
    });
    skillsModelChain = run.catch(() => undefined);
    return run;
  };
  const querySkills = (handle: NonNullable<typeof appData.skillsData>, query: Omit<SkillsQueryArgs, "signature">) =>
    createMainCommands().skillsQuery({ signature: handle.signature, ...query });
  /** One tree as the JSON text the renderer parses (main never parses it). */
  const requestSkillsTreeJson = (subtype: string, subtypeIndex: number, requestId?: string) =>
    runSkillsModelCall(async (handle) => {
      const json = await getMainBackend().command(
        "skills_tree",
        JSON.stringify({
          signature: handle.signature,
          subtype,
          subtypeIndex,
          iconGeneration: handle.iconGeneration,
          ...(requestId ? { requestId } : {}),
        }),
        null,
      );
      await absorbPendingSkillsIcons(handle);
      return json;
    });
  const getCachedSkillsSelection = async () => {
    return runSkillsModelCall(async (handle) => {
      const currentSubtype = appData.lastSkillsSelection?.currentSubtype;
      const currentSubtypeIndex = appData.lastSkillsSelection?.currentSubtypeIndex ?? 0;
      if (currentSubtype) {
        const info = await querySkills(handle, {
          kind: "setInfo",
          subtype: currentSubtype,
          subtypeIndex: currentSubtypeIndex,
        }).catch(() => undefined);
        if (info?.setKey) return { currentSubtype, currentSubtypeIndex };
      }
      return handle.defaultSubtype ? { currentSubtype: handle.defaultSubtype, currentSubtypeIndex: 0 } : undefined;
    });
  };
  /**
   * One skills build at a time: the model in the backend is replaced by a build for other mods.
   */
  const skillsDataBuilds = createSerializedBuilds();
  const getSkillsDataHandleKey = (mods: Mod[]) =>
    buildSkillsHandleKey(buildSkillsDataSignature(mods, appData.currentGame), appData.currentLanguage ?? "en");
  /** The skills handle for `handleKey` if there is one (a degraded one included). */
  const skillsHandleFor = (handleKey: string) =>
    appData.skillsData && appData.lastSkillsDataSignature === handleKey ? appData.skillsData : undefined;
  /** Whether the skills handle for `handleKey` can be used as it is: there is one and it needs no rebuild. */
  const hasUsableSkillsHandle = (handleKey: string, capture?: FeatureCapture) => {
    const handle = skillsHandleFor(handleKey);
    const confirmedNow = () =>
      capture &&
      (appData.currentGame !== capture.game ||
        appData.gamesToGameFolderPaths[capture.game]?.dataFolder !== capture.dataFolder)
        ? undefined
        : getConfirmedMainVanillaPackIndexNumber(capture?.request);
    return !!handle && !needsDegradedRebuild(handle.degraded, performance.now(), confirmedNow);
  };
  /**
   * The key and the capture are made in this tick, before the build is queued (the capture also for a call that finds a
   * handle: a build that waits behind another one may find it replaced, and still uses its own game, language and mods).
   */
  const getSkillsData = async (mods: Mod[]) => {
    const handleKey = getSkillsDataHandleKey(mods);
    const capture = captureFeatureInputs(mods, skillsTablePathPrefixes(), skillsCoreCacheRelativePath);
    return skillsDataBuilds.run(handleKey, () => buildSkillsData(mods, handleKey, capture));
  };
  /** Runs `step` after every model call in flight, and before the ones behind it (they use the handle it leaves). */
  const runSkillsExclusive = <T>(step: () => Promise<T>) => {
    const run = skillsModelChain.then(step);
    skillsModelChain = run.then(
      () => undefined,
      () => undefined,
    );
    return run;
  };
  /** What a handle that is used as it is gets: the user's selection again, else the default tree. */
  const continueWithCachedSkillsSelection = async () => {
    console.log("getSkillsData: using in-memory cached skills data");
    const cachedSelection = await getCachedSkillsSelection();
    if (cachedSelection) {
      await getSkillsForSubtype(cachedSelection.currentSubtype, cachedSelection.currentSubtypeIndex);
    }
  };
  /** One build of the model for the capture: the model, its icons and the handle (not stored yet). */
  const buildSkillsHandle = async (capture: FeatureCapture) => {
    const { inputs, confirmation } = await prepareFeatureInputs(capture, false);
    const result = await createMainCommands().skillsBuild(buildSkillsBuildArgs(inputs));
    const handle: NonNullable<typeof appData.skillsData> = {
      game: capture.game,
      signature: result.signature,
      iconGeneration: 0,
      defaultSubtype: result.defaultSubtype ?? undefined,
      defaultIndex: result.defaultIndex,
      degraded: degradedStateOf(result, confirmation, performance.now()),
    };
    handle.iconGeneration =
      (await readIconLoadsFromPacks(result.iconLoadPlan, capture.game).catch((error) => {
        console.warn("Could not load skills build icons:", error);
        return undefined;
      })) ?? 0;
    return handle;
  };
  const buildSkillsData = async (mods: Mod[], handleKey: string, capture: FeatureCapture | undefined) => {
    console.log(
      "getSkillsData:",
      mods.map((mod) => mod.name),
    );
    if (hasUsableSkillsHandle(handleKey, capture)) {
      await continueWithCachedSkillsSelection();
      return;
    }
    if (!capture) return;
    const old = skillsHandleFor(handleKey);
    if (old) {
      // A model built without the vanilla pack index is built again: with the other model calls held back for the swap
      // (so none pairs the new icons with the old handle), and the old handle kept if the rebuild fails.
      try {
        await runSkillsExclusive(async () => {
          const handle = await buildSkillsHandle(capture);
          appData.skillsData = handle;
          appData.lastSkillsDataSignature = handleKey;
        });
      } catch (error) {
        console.log(
          "Rebuilding the skills model that was built without the vanilla pack index failed; keeping it:",
          error,
        );
        const triedAt = performance.now();
        old.degraded = { ...old.degraded, triedAt, cooldownUntil: triedAt + DEGRADED_RETRY_MS };
      }
      await continueWithCachedSkillsSelection();
      return;
    }
    const handle = await runSkillsExclusive(async () => {
      const built = await buildSkillsHandle(capture);
      appData.skillsData = built;
      appData.lastSkillsDataSignature = handleKey;
      return built;
    });
    if (!handle.defaultSubtype) return;
    const defaultTree = await requestSkillsTreeJson(handle.defaultSubtype, handle.defaultIndex);
    if (!defaultTree) return;
    appData.queuedSkillsData = defaultTree;
    pushSkillsDataToMainWindow();
    if (windows.skillsWindow) {
      sendQueuedDataToSkills();
    }
  };
  const getSkillsForSubtype = async (subtype: string, subtypeIndex: number, requestId?: string) => {
    console.log("getSkillsForSubtype:", subtype);
    appData.lastSkillsSelection = {
      currentSubtype: subtype,
      currentSubtypeIndex: subtypeIndex,
    };
    if (!appData.skillsData) {
      await getSkillsData(appData.enabledMods);
      if (appData.skillsData) await getSkillsForSubtype(subtype, subtypeIndex, requestId);
      return;
    }
    const skillsForSubtype = await requestSkillsTreeJson(subtype, subtypeIndex, requestId);
    if (!skillsForSubtype) return;
    appData.queuedSkillsData = skillsForSubtype;
    if (appData.skillTreesDisplayMode === "tab") {
      pushSkillsDataToMainWindow();
    }
    if (windows.skillsWindow) {
      sendQueuedDataToSkills();
    }
  };
  /**
   * Everything the skill tree editor's pickers offer: every skill, every character effect, and the
   * whole icon record, as the JSON text the renderer parses.
   *
   * Asked for when the editor opens rather than sent with the tree: it is several megabytes against a few
   * dozen icons for the tree itself, for a modders-only feature most sessions never open.
   */
  ipcMain.handle("getSkillsEditorData", async (): Promise<string | undefined> => {
    return runSkillsModelCall(async (handle) => {
      const json = await getMainBackend().command(
        "skills_editor_data",
        JSON.stringify({ signature: handle.signature, iconGeneration: handle.iconGeneration }),
        null,
      );
      await absorbPendingSkillsIcons(handle);
      return json;
    });
  });
  const parseOptionalNumber = (value: unknown, fallback = 0) => {
    if (value == null || `${value}`.trim() === "") return fallback;
    const parsed = Number.parseInt(`${value}`, 10);
    return Number.isFinite(parsed) ? parsed : fallback;
  };
  const parseOptionalBool = (value: unknown, fallback = false) => {
    if (value == null) return fallback;
    const asString = `${value}`.trim().toLowerCase();
    if (asString === "true" || asString === "1") return true;
    if (asString === "false" || asString === "0") return false;
    return fallback;
  };
  const cacheUnitViewerAsset = (
    session: UnitViewerSession,
    normalizedPath: string,
    entry: { buffer: Buffer; mimeType: string; bytes: number; resolvedPath: string },
  ) => {
    while (session.assetCacheBytes + entry.bytes > UNIT_VIEWER_ASSET_CACHE_MAX_BYTES && session.assetCache.size > 0) {
      const oldestKey = session.assetCache.keys().next().value as string | undefined;
      if (!oldestKey) break;
      const oldest = session.assetCache.get(oldestKey);
      session.assetCache.delete(oldestKey);
      session.assetCacheBytes -= oldest?.bytes || 0;
    }
    session.assetCache.set(normalizedPath, entry);
    session.assetCacheBytes += entry.bytes;
  };

  const takeCachedUnitViewerAsset = (session: UnitViewerSession, normalizedPath: string) => {
    const cached = session.assetCache.get(normalizedPath);
    if (!cached) return undefined;
    session.assetCache.delete(normalizedPath);
    session.assetCache.set(normalizedPath, cached);
    return cached;
  };

  /**
   * The packs worth opening for a set of asset paths, highest priority first.
   *
   * A session's pack list is every vanilla pack the game ships bar the audio and terrain ones -
   * around 200 of them - and the walk below used to open each one's index in turn until the file
   * turned up, worst of all for a path nothing carries, which paid for all 200. The mods stay in the
   * walk: there are a handful and they outrank vanilla anyway. Vanilla is asked of the global file
   * index instead, which names the pack that wins a path without opening anything, and answers for
   * every vanilla pack there is - so a path it does not know is one no vanilla pack holds.
   *
   * Falls back to the whole list wherever the index cannot answer for certain: no index at all, or a
   * winning pack this session's filter excludes, where whether some lower-priority pack it does hold
   * carries the file too is exactly what the index cannot say.
   */
  const narrowUnitViewerAssetPackPaths = async (session: UnitViewerSession, normalizedPaths: readonly string[]) => {
    const packPathsByPriority = session.assetPackPaths.toReversed();
    const request = captureMainVanillaPackIndexRequest();
    const resolution = await resolveMainVanillaPackIndex(request);
    return selectMainVanillaPackPathsToSearch(
      request,
      // Every spelling the walk itself would try, so a pack is kept if it wins any of them.
      normalizedPaths.flatMap((normalizedPath) => getUnitViewerAssetCandidates(normalizedPath)),
      packPathsByPriority,
      // The session's paths were built by joining these very names onto the data folder, so this
      // tells its vanilla packs from its mods exactly the way the list was assembled.
      [...appData.allVanillaPackNames].map((packName) => packName.toLowerCase()),
      resolution,
    );
  };

  const getUnitViewerAsset = async (session: UnitViewerSession, requestedPath: string) => {
    const normalized = normalizePackFilePath(requestedPath).toLowerCase();
    const cached = takeCachedUnitViewerAsset(session, normalized);
    if (cached) return cached;
    const candidates = getUnitViewerAssetCandidates(normalized);
    for (const packPath of await narrowUnitViewerAssetPackPaths(session, [normalized])) {
      const pack = await getOrLoadPackFromAppData(packPath);
      if (!pack) continue;
      const indexedFile = candidates
        .map((candidate) => findPackedFileCaseInsensitive(pack, candidate))
        .find((candidate): candidate is PackedFile => !!candidate);
      if (!indexedFile) continue;
      await readFromExistingPack(pack, { filesToRead: [indexedFile.name], skipParsingTables: true });
      const loadedFile = findPackedFileCaseInsensitive(pack, indexedFile.name);
      if (!loadedFile?.buffer) continue;
      const entry = {
        buffer: loadedFile.buffer,
        mimeType: getPackedFileMimeType(loadedFile.name) || "image/png",
        bytes: loadedFile.buffer.length,
        resolvedPath: loadedFile.name,
      };
      cacheUnitViewerAsset(session, normalized, entry);
      return entry;
    }
    return undefined;
  };

  /**
   * Resolves many assets with at most one read per pack instead of one per asset: each pack is
   * asked for every asset still outstanding, and all of its hits are read in a single call.
   *
   * `withPayload: false` warms the session cache and reports only which paths resolved, which is
   * what every caller but the cache build wants: the images themselves are served over the asset
   * protocol out of that same cache, so nothing has to carry them.
   */
  const loadUnitViewerAssets = async (session: UnitViewerSession, requestedPaths: string[], withPayload: boolean) => {
    const assets: Record<string, AssetBytes> = {};
    const resolved: string[] = [];
    const outstanding = new Map<string, string[]>();
    const resolveFor = (requestedPath: string, entry: AssetBytes) => {
      resolved.push(requestedPath);
      if (withPayload) assets[requestedPath] = { buffer: entry.buffer, mimeType: entry.mimeType };
    };
    for (const requestedPath of requestedPaths) {
      const normalized = normalizePackFilePath(requestedPath).toLowerCase();
      const cached = takeCachedUnitViewerAsset(session, normalized);
      if (cached) {
        resolveFor(requestedPath, cached);
        continue;
      }
      const requestedFor = outstanding.get(normalized) || [];
      requestedFor.push(requestedPath);
      outstanding.set(normalized, requestedFor);
    }

    // Narrowed once against everything still outstanding rather than per pack: the set only shrinks
    // as the walk resolves paths, so the list picked here stays a superset of what is still wanted.
    for (const packPath of await narrowUnitViewerAssetPackPaths(session, Array.from(outstanding.keys()))) {
      if (outstanding.size === 0) break;
      const pack = await getOrLoadPackFromAppData(packPath);
      if (!pack) continue;
      const fileNamesByAsset = findUnitViewerAssetFiles(pack.packedFiles, outstanding.keys());
      if (fileNamesByAsset.size === 0) continue;
      await readFromExistingPack(pack, {
        filesToRead: Array.from(fileNamesByAsset.values()),
        skipParsingTables: true,
      });
      for (const [normalized, fileName] of fileNamesByAsset) {
        const loadedFile = findPackedFileCaseInsensitive(pack, fileName);
        if (!loadedFile?.buffer) continue;
        const entry = {
          buffer: loadedFile.buffer,
          mimeType: getPackedFileMimeType(loadedFile.name) || "image/png",
          bytes: loadedFile.buffer.length,
          resolvedPath: loadedFile.name,
        };
        cacheUnitViewerAsset(session, normalized, entry);
        for (const requestedPath of outstanding.get(normalized) || []) resolveFor(requestedPath, entry);
        outstanding.delete(normalized);
      }
    }
    return { assets, resolved };
  };

  /** The packs the Unit Viewer reads assets from: the vanilla ones in the game's order, then the mods, last wins. */
  const getUnitViewerAssetPackPaths = (enabledMods: Mod[]) => {
    const dataFolder = appData.gamesToGameFolderPaths.wh3.dataFolder ?? "";
    return [...appData.allVanillaPackNames]
      .filter(
        (packName) =>
          !packName.startsWith("audio_") &&
          !packName.startsWith("movies") &&
          !packName.startsWith("terrain") &&
          !packName.startsWith("tile"),
      )
      .map((packName) => nodePath.join(dataFolder, packName))
      .concat(
        sortByNameAndLoadOrder(enabledMods)
          .toReversed()
          .map((mod) => mod.path),
      );
  };
  /**
   * The Unit Viewer model lives in the Rust backend; this is its handle (the signature every `unit_viewer_*` command
   * passes back and the icon asset generation the stat icon URLs carry), kept under the key of the mods the renderer
   * asked for. The backend answers a rebuild with the same signature from memory.
   */
  type UnitViewerHandle = { key: string; signature: string; iconGeneration: number; degraded: DegradedState };
  let unitViewerHandle: UnitViewerHandle | undefined;
  const getUnitViewerHandleKey = (enabledMods: Mod[]) =>
    hash({
      game: appData.currentGame,
      language: appData.currentLanguage || "",
      dataFolder: appData.gamesToGameFolderPaths[appData.currentGame]?.dataFolder || "",
      enabledMods: sortByNameAndLoadOrder(enabledMods).map((mod) => ({
        path: mod.path,
        loadOrder: mod.loadOrder,
        lastChangedLocal: mod.lastChangedLocal,
      })),
    });
  /** One Unit Viewer build at a time: the model in the backend is replaced by a build for other mods. */
  const unitViewerBuilds = createSerializedBuilds();
  /** The build of a handle: the finished model on disk first (no index work), then the full build from the capture. */
  const buildUnitViewerHandle = async (cacheKey: string, capture: FeatureCapture): Promise<UnitViewerHandle> => {
    const quick = await prepareFeatureInputs(capture, true);
    let result = await createMainCommands().unitViewerBuild(buildUnitViewerBuildArgs(quick.inputs, true));
    let confirmation: number | undefined;
    if (!result.ready) {
      const full = await prepareFeatureInputs(capture, false);
      confirmation = full.confirmation;
      result = await createMainCommands().unitViewerBuild(buildUnitViewerBuildArgs(full.inputs));
    }
    // The backend read the stat icon bytes (or took them from the model cache): no pack is opened here.
    const iconGeneration = registerIconAssets(
      Object.fromEntries(
        result.statIcons.map((icon) => [
          icon.path,
          {
            buffer: Buffer.from(icon.bytesBase64, "base64"),
            mimeType: getPackedFileMimeType(icon.path) || "image/png",
          },
        ]),
      ),
    );
    return {
      key: cacheKey,
      signature: result.signature,
      iconGeneration,
      degraded: degradedStateOf(result, confirmation, performance.now()),
    };
  };
  const ensureUnitViewerHandle = async (enabledMods: Mod[]): Promise<UnitViewerHandle> => {
    if (appData.currentGame !== "wh3") throw new Error("Unit Viewer is available only for Warhammer 3");
    if (!appData.gamesToGameFolderPaths.wh3.dataFolder) throw new Error("Warhammer 3 data folder is not configured");
    // The key and the capture are made in this tick, before anything is awaited or queued.
    const cacheKey = getUnitViewerHandleKey(enabledMods);
    const handle = await ensureFeatureHandle<UnitViewerHandle>({
      key: cacheKey,
      current: () => unitViewerHandle,
      queue: unitViewerBuilds,
      capture: () =>
        captureFeatureInputs(
          enabledMods,
          unitViewerTablePathPrefixes((tableName) => resolveTable(tableName)),
          unitViewerCoreCacheRelativePath,
        ),
      build: (capture) => buildUnitViewerHandle(cacheKey, capture),
      store: (built) => {
        unitViewerHandle = built;
      },
    });
    if (!handle) throw new Error("Warhammer 3 data folder is not configured");
    return handle;
  };
  /** Runs a call against the model for `enabledMods`; a model the backend lost is rebuilt once and the call repeated. */
  const runUnitViewerCall = async <T>(
    enabledMods: Mod[],
    call: (handle: UnitViewerHandle) => Promise<T>,
  ): Promise<T> => {
    const handle = await ensureUnitViewerHandle(enabledMods);
    try {
      return await call(handle);
    } catch (error) {
      if (!isUnitViewerModelGone(error)) throw error;
      if (unitViewerHandle === handle) unitViewerHandle = undefined;
      return call(await ensureUnitViewerHandle(enabledMods));
    }
  };
  /** The answers of `unit_viewer_catalog` / `unit_viewer_parts` are JSON text; `{success, ...}` is spliced in front. */
  const withBackendJsonFields = (text: string, fields: Record<string, unknown>) => {
    const head = JSON.stringify(fields).slice(0, -1);
    return text === "{}" ? `${head}}` : `${head},${text.slice(1)}`;
  };

  ipcMain.handle("getVisualsUnitParts", async (_event, enabledMods: Mod[]) => {
    try {
      const text = await runUnitViewerCall(enabledMods, (handle) =>
        getMainBackend().command("unit_viewer_parts", JSON.stringify({ signature: handle.signature }), null),
      );
      return withBackendJsonFields(text, { success: true });
    } catch (error) {
      return { success: false, error: error instanceof Error ? error.message : String(error) };
    }
  });

  ipcMain.handle("getUnitViewerCatalog", async (_event, enabledMods: Mod[]) => {
    try {
      const text = await runUnitViewerCall(enabledMods, (handle) =>
        getMainBackend().command(
          "unit_viewer_catalog",
          JSON.stringify({ signature: handle.signature, iconGeneration: handle.iconGeneration }),
          null,
        ),
      );
      const sessionId = randomUUID();
      unitViewerSessions.set(sessionId, {
        sessionId,
        enabledMods: [...enabledMods],
        assetPackPaths: getUnitViewerAssetPackPaths(enabledMods),
        assetCache: new Map(),
        assetCacheBytes: 0,
        pendingAssets: new Map(),
        variantMeshCatalogs: new Map(),
        createdAt: Date.now(),
      });
      // The one being replaced is kept, and nothing older.
      //
      // Every asset URL carries the session it was built for, and a reload rebuilds all of them, so
      // a session two catalogs back can no longer be addressed by anything the renderer draws - it
      // is unreachable bytes, up to the asset cache cap each. The one slot of slack covers the
      // requests already in flight when the swap happens.
      while (unitViewerSessions.size > 2) {
        const oldest = Array.from(unitViewerSessions.values()).sort((a, b) => a.createdAt - b.createdAt)[0];
        if (!oldest) break;
        unitViewerSessions.delete(oldest.sessionId);
      }
      // The catalog is large: it travels as the backend's JSON text and is parsed in the preload.
      return withBackendJsonFields(text, { success: true, sessionId });
    } catch (error) {
      console.error("Failed to build Unit Viewer catalog:", error);
      return { success: false, error: error instanceof Error ? error.message : "Failed to load units" };
    }
  });

  ipcMain.handle("getUnitViewerDetails", async (_event, sessionId: string, unitKey: string) => {
    try {
      const session = unitViewerSessions.get(sessionId);
      if (!session) return { success: false, error: "Unit Viewer session expired" };
      const details = await runUnitViewerCall(session.enabledMods, (handle) =>
        createMainCommands().unitViewerDetails({ signature: handle.signature, unitKey }),
      );
      if (!details) return { success: false, error: `Unit ${unitKey} was not found` };
      // Warmed in one pass over the packs rather than one request per icon, then handed over as URLs
      // the protocol serves straight from that session cache.
      const { resolved } = await loadUnitViewerAssets(session, details.iconPaths, false);
      const icons = Object.fromEntries(
        resolved.map((iconPath) => [iconPath, unitAssetUrl(sessionId, iconPath)] as const),
      );
      return { success: true, unit: details.unit, icons };
    } catch (error) {
      return { success: false, error: error instanceof Error ? error.message : "Failed to load unit" };
    }
  });

  ipcMain.handle("getUnitPainterFactionMaskBindings", async (_event, sessionId: string, assetPath: string) => {
    try {
      const session = unitViewerSessions.get(sessionId);
      if (!session) return { success: false, error: "Unit Viewer session expired" };
      const rootPath = normalizePackFilePath(assetPath || "");
      if (!rootPath) return { success: false, error: "Missing variantmeshdefinition path" };
      const queue = [rootPath];
      const seen = new Set<string>();
      const bindings: Array<{ baseColourSourcePath: string; baseColourPreviewFileNames: string[]; maskUrl: string }> =
        [];
      const bindingKeys = new Set<string>();
      while (queue.length > 0) {
        const requestedPath = queue.shift()!;
        const key = normalizePackFilePathKey(requestedPath);
        if (!key || seen.has(key)) continue;
        seen.add(key);
        const extension = getSupportedVisualDependencyExtension(requestedPath);
        if (extension !== "variantmeshdefinition" && extension !== "wsmodel" && extension !== "xml.material") continue;
        const asset = await getUnitViewerAsset(session, requestedPath);
        if (!asset) continue;
        const text = decodePackedAssetText(asset.buffer);
        if (!text) continue;
        if (extension === "xml.material") {
          const textures = getVisualMaterialFactionTextures(text);
          if (textures?.baseColourPath && textures.maskPath) {
            const basePath = textures.baseColourPath;
            const maskPath = textures.maskPath;
            const bindingKey = `${normalizePackFilePathKey(basePath)}\0${normalizePackFilePathKey(maskPath)}`;
            if (!bindingKeys.has(bindingKey)) {
              bindingKeys.add(bindingKey);
              const normalizedBasePath = basePath.replaceAll("\\", "/").trim().toLowerCase();
              const stem =
                basePath
                  .split(/[\\/]/)
                  .pop()
                  ?.replace(/\.[^.]+$/, "") || "texture";
              const cacheKey = `${normalizedBasePath}|default|False|ktx2|srgb=True`;
              const hash = createHash("sha256").update(`${normalizedBasePath}|${cacheKey}`).digest("hex").slice(0, 10);
              bindings.push({
                baseColourSourcePath: basePath,
                baseColourPreviewFileNames: [`${stem}_${hash}.ktx2`, `${stem}.ktx2`],
                maskUrl: unitAssetUrl(sessionId, maskPath),
              });
            }
          }
        }
        for (const reference of getSupportedVisualReferences(text)) {
          const referenceExtension = getSupportedVisualDependencyExtension(reference);
          if (
            referenceExtension === "variantmeshdefinition" ||
            referenceExtension === "wsmodel" ||
            referenceExtension === "xml.material"
          ) {
            queue.push(reference);
          }
        }
      }
      return { success: true, bindings };
    } catch (error) {
      return {
        success: false,
        error: error instanceof Error ? error.message : "Failed to resolve faction-colour masks",
      };
    }
  });

  ipcMain.handle("getUnitViewerVariantMeshCatalog", async (_event, sessionId: string, assetPath: string) => {
    try {
      const session = unitViewerSessions.get(sessionId);
      if (!session) return { success: false, error: "Unit Viewer session expired" };
      const normalizedPath = normalizePackFilePath(assetPath || "");
      if (!normalizedPath) return { success: false, error: "Missing variantmeshdefinition path" };
      const cacheKey = normalizedPath.toLowerCase();
      const cached = session.variantMeshCatalogs.get(cacheKey);
      const catalogPromise =
        cached ||
        buildVariantMeshCatalog(normalizedPath, async (definitionPath) => {
          const asset = await getUnitViewerAsset(session, definitionPath);
          return asset ? decodePackedAssetText(asset.buffer) : undefined;
        });
      if (!cached) session.variantMeshCatalogs.set(cacheKey, catalogPromise);
      try {
        return { success: true, catalog: await catalogPromise };
      } catch (error) {
        if (session.variantMeshCatalogs.get(cacheKey) === catalogPromise) session.variantMeshCatalogs.delete(cacheKey);
        throw error;
      }
    } catch (error) {
      return {
        success: false,
        error: error instanceof Error ? error.message : "Failed to resolve unit appearances",
      };
    }
  });

  ipcMain.handle(
    "getUnitViewerAnimationBinClips",
    async (_event, sessionId: string, tableName: string, profile = "ground") => {
      try {
        const session = unitViewerSessions.get(sessionId);
        if (!session) return { success: false, error: "Unit Viewer session expired" };
        if (!/^[\w.-]+$/.test(tableName || "")) return { success: false, error: "Invalid animation table" };
        const asset = await getUnitViewerAsset(session, `animations\\database\\battle\\bin\\${tableName}.bin`);
        if (!asset) return { success: false, error: "Animation table not found" };
        if (profile !== "ground" && profile !== "rider" && profile !== "flying" && profile !== "riderFlying") {
          return { success: false, error: "Invalid animation profile" };
        }
        const standing = pickBinStandingEntry(asset.buffer, profile);
        return {
          success: true,
          clips: extractBinAnimClipPaths(asset.buffer),
          standingClip: standing?.clip,
          standingClipMetadataPath: standing?.metadataPath,
          fragmentPath: `animations/database/battle/bin/${tableName}.bin`,
        };
      } catch (error) {
        return { success: false, error: error instanceof Error ? error.message : "Failed to read animation table" };
      }
    },
  );

  ipcMain.handle("getUnitViewerSkeletonAnim", async (_event, sessionId: string, assetPath: string) => {
    try {
      const session = unitViewerSessions.get(sessionId);
      if (!session) return { success: false, error: "Unit Viewer session expired" };
      const normalizedPath = normalizePackFilePath(assetPath || "");
      if (!/\.anim$/i.test(normalizedPath)) return { success: false, error: "Not an animation path" };
      let asset = await getUnitViewerAsset(session, normalizedPath);
      if (!asset && /\\tech\\[^\\]+\.anim$/i.test(normalizedPath)) {
        const folder = normalizedPath.slice(0, normalizedPath.lastIndexOf("\\") + 1);
        const request = captureMainVanillaPackIndexRequest();
        const availablePaths = new Set<string>();
        const sessionPackNames = new Set(
          session.assetPackPaths.map((packPath) => nodePath.basename(packPath).toLowerCase()),
        );
        const vanillaFiles = await filesUnderPrefixMainVanillaPackIndex(request, folder);
        if (vanillaFiles !== undefined) {
          for (const { path: filePath, packName } of vanillaFiles) {
            if (sessionPackNames.has(packName.toLowerCase())) availablePaths.add(filePath);
          }
        }
        const vanillaNames = new Set([...appData.allVanillaPackNames].map((name) => name.toLowerCase()));
        for (const packPath of session.assetPackPaths) {
          if (vanillaFiles !== undefined && vanillaNames.has(nodePath.basename(packPath).toLowerCase())) continue;
          const pack = await getOrLoadPackFromAppData(packPath);
          for (const file of pack?.packedFiles ?? []) {
            if (file.name.toLowerCase().startsWith(folder.toLowerCase())) availablePaths.add(file.name);
          }
        }
        const fallbackPath = findTechAnimationFallback(normalizedPath, availablePaths);
        if (fallbackPath) asset = await getUnitViewerAsset(session, fallbackPath);
      }
      if (!asset) return { success: false, error: "Animation not found" };
      return { success: true, bones: parseTwAnimSkeleton(asset.buffer), resolvedPath: asset.resolvedPath };
    } catch (error) {
      return { success: false, error: error instanceof Error ? error.message : "Failed to read animation skeleton" };
    }
  });

  /**
   * The unit viewer's images, served to `<img>` rather than sent as payloads.
   *
   * A miss still reads the file out of the packs, so a card nothing prewarmed still appears; the
   * prewarm below is what keeps a whole roster to one read per pack instead of one per card.
   */
  registerAssetProtocol({
    resolveMapCacheImage: (signature, imageName) =>
      resolveEsfMapCachedImage(app.getPath("userData"), signature, imageName),
    resolveUnitViewerAsset: async (sessionId, assetPath) => {
      const session = unitViewerSessions.get(sessionId);
      if (!session) return undefined;
      // The roster paints every card at once, so these arrive in a burst. Waiting behind a prewarm
      // lets that one pass over the packs serve the whole burst, and the pending map collapses what
      // is left: without either, a hundred images would start a hundred reads of the same packs.
      await session.pendingPrewarm?.catch(() => undefined);
      const normalized = normalizePackFilePath(assetPath).toLowerCase();
      const pending = session.pendingAssets.get(normalized);
      if (pending) return await pending;
      const load = getUnitViewerAsset(session, assetPath).finally(() => session.pendingAssets.delete(normalized));
      session.pendingAssets.set(normalized, load);
      const resolved = await load;
      if (!resolved) return undefined;
      const image = getPackedFileImageData(resolved.buffer, resolved.resolvedPath);
      return { buffer: image.buffer, mimeType: image.mimeType || resolved.mimeType };
    },
    resolveVisualsDdsPreview: getVisualsDdsPreview,
  });

  ipcMain.handle("prewarmUnitViewerAssets", async (_event, sessionId: string, assetPaths: string[]) => {
    try {
      const session = unitViewerSessions.get(sessionId);
      if (!session) return { success: false, error: "Unit Viewer session expired" };
      const prewarm = loadUnitViewerAssets(session, Array.from(new Set(assetPaths || [])), false);
      session.pendingPrewarm = prewarm;
      try {
        const { resolved } = await prewarm;
        return { success: true, resolved };
      } finally {
        if (session.pendingPrewarm === prewarm) session.pendingPrewarm = undefined;
      }
    } catch (error) {
      return { success: false, error: error instanceof Error ? error.message : "Failed to load assets" };
    }
  });

  const getTechnologyIconNameFromPath = (iconPath: string | null | undefined) => {
    if (!iconPath || iconPath.trim() === "") return "";
    return iconPath
      .trim()
      .replace(/^.*[\\/]/, "")
      .replace(/\.(png|jpg|jpeg)$/i, "");
  };
  const getTechnologyBuildingLevelForWrite = (
    buildingLevel: string | null | undefined,
    originalTechnologyRow?: Record<string, string>,
  ) => {
    if (buildingLevel === null) return "";
    const explicitBuildingLevel = (buildingLevel || "").trim();
    if (explicitBuildingLevel !== "") return explicitBuildingLevel;
    if (originalTechnologyRow && "building_level" in originalTechnologyRow) {
      return originalTechnologyRow.building_level || "";
    }
    return "wh_main_chs_port_ruin";
  };
  const allocateTechnologyUniqueIndex = (usedIndexes: Set<string>) => {
    let nextUniqueIndex = "";
    do {
      nextUniqueIndex = randomInt(1, 0x7fffffff).toString();
    } while (usedIndexes.has(nextUniqueIndex));
    usedIndexes.add(nextUniqueIndex);
    return nextUniqueIndex;
  };
  const getTechnologyDataCacheKey = () =>
    hash({
      game: appData.currentGame,
      language: appData.currentLanguage || "",
      useEnglishLocalizations: appData.isUsingEnglishLocalizations,
      dataFolder: appData.gamesToGameFolderPaths[appData.currentGame]?.dataFolder || "",
      enabledMods: sortByNameAndLoadOrder(appData.enabledMods).map((mod) => ({
        path: mod.path,
        loadOrder: mod.loadOrder,
        lastChangedLocal: mod.lastChangedLocal,
      })),
    });
  /**
   * The technology model lives in the Rust backend; this is its handle (the signature every tech command passes back
   * and the icon asset generation the URLs carry), kept under the key of the mods, game, language and English option it
   * was built for. Saves, language and mod changes drop it; the backend answers a rebuild with the same signature from
   * memory.
   */
  type TechnologyHandle = {
    key: string;
    game: SupportedGames;
    signature: string;
    iconGeneration: number;
    degraded: DegradedState;
  };
  class TechnologyHandleChangedError extends Error {}
  let technologyHandle: TechnologyHandle | undefined;
  const invalidateTechnologyData = () => {
    technologyHandle = undefined;
  };
  /** One technology build at a time: the model in the backend is replaced by a build for other mods. */
  const technologyDataBuilds = createSerializedBuilds();
  let nextTechnologySaveViewId = 0;
  const buildTechnologyHandle = async (cacheKey: string, capture: FeatureCapture): Promise<TechnologyHandle> => {
    const { inputs, confirmation } = await prepareFeatureInputs(capture, false);
    const result = await createMainCommands().techBuild(
      buildTechBuildArgs({ ...inputs, useEnglishLocalizations: capture.isUsingEnglishLocalizations }),
    );
    const iconGeneration =
      (await readIconLoadsFromPacks(result.iconLoadPlan, capture.game).catch((error) => {
        console.warn("Could not load technology build icons:", error);
        return undefined;
      })) ?? 0;
    return {
      key: cacheKey,
      game: capture.game,
      signature: result.signature,
      iconGeneration,
      degraded: degradedStateOf(result, confirmation, performance.now()),
    };
  };
  const ensureTechnologyHandle = async (): Promise<TechnologyHandle | undefined> => {
    // The key and the capture are made in this tick, before anything is awaited or queued.
    const cacheKey = getTechnologyDataCacheKey();
    return ensureFeatureHandle<TechnologyHandle>({
      key: cacheKey,
      current: () => technologyHandle,
      queue: technologyDataBuilds,
      capture: () =>
        captureFeatureInputs(
          appData.enabledMods,
          techTablePathPrefixes((tableName) => resolveTable(tableName)),
          techCoreCacheRelativePath,
        ),
      build: (capture) => buildTechnologyHandle(cacheKey, capture),
      store: (built) => {
        technologyHandle = built;
      },
    });
  };
  /** Runs a call against the current model; a model the backend lost is rebuilt once and the call repeated. */
  const runTechnologyCall = async <T>(call: (handle: TechnologyHandle) => Promise<T>): Promise<T | undefined> => {
    const handle = await ensureTechnologyHandle();
    if (!handle) return undefined;
    try {
      return await call(handle);
    } catch (error) {
      if (!isTechModelGone(error) && !(error instanceof TechnologyHandleChangedError)) throw error;
      if (technologyHandle === handle) technologyHandle = undefined;
      const rebuilt = await ensureTechnologyHandle();
      return rebuilt ? await call(rebuilt) : undefined;
    }
  };
  const queryTechnology = (handle: TechnologyHandle, kind: string, keys?: string[]) =>
    createMainCommands().techQuery({ signature: handle.signature, kind, ...(keys ? { keys } : {}) });
  /**
   * What `saveTechnologyPack` / `saveTechnologyChanges` read of the model: the row records, effect lookups, tabs,
   * groups, the used unique indexes and the original texts of every technology, in the shape of the old in-process
   * maps. Loaded once per save (a save is rare and these are a few thousand small rows).
   */
  const loadTechnologySaveView = async (handle: TechnologyHandle) => {
    const [sets, setRows, nodeRows, linkRows, technologyRows, effectRows, effectScopes, technologyToEffects] =
      await Promise.all([
        getMainBackend().command("tech_node_sets", JSON.stringify({ signature: handle.signature }), null),
        queryTechnology(handle, "setRows"),
        queryTechnology(handle, "nodeRows"),
        queryTechnology(handle, "linkRows"),
        queryTechnology(handle, "technologyRows"),
        queryTechnology(handle, "effectRows"),
        queryTechnology(handle, "effectScopes"),
        queryTechnology(handle, "technologyToEffects"),
      ]);
    const [uiTabToNodes, uiGroups, uniqueIndexes] = await Promise.all([
      queryTechnology(handle, "uiTabToNodes"),
      queryTechnology(handle, "uiGroups"),
      queryTechnology(handle, "usedUniqueIndexes"),
    ]);
    const technologyRowsByKey = technologyRows.rows ?? {};
    const locKeys = Object.keys(technologyRowsByKey).flatMap((key) => [
      `technologies_onscreen_name_${key}`,
      `technologies_short_description_${key}`,
      `technologies_long_description_${key}`,
    ]);
    const locs = (await queryTechnology(handle, "locs", locKeys)).locs ?? {};
    return {
      setsByKey: Object.fromEntries(
        (JSON.parse(sets) as TechnologyNodeSetSummary[]).map((nodeSet) => [nodeSet.key, nodeSet]),
      ),
      setRowsByKey: setRows.rows ?? {},
      nodesByKey: nodeRows.rows ?? {},
      nodeRowsByKey: nodeRows.rows ?? {},
      linkRowsByKey: linkRows.rows ?? {},
      technologyRowsByKey,
      technologyEffectRowsByKey: effectRows.effectRows ?? {},
      technologyEffectScopesByKey: effectScopes.effectScopes ?? {},
      technologyToEffects: Object.fromEntries(
        Object.entries(technologyToEffects.technologyToEffects ?? {}).map(([technologyKey, effects]) => [
          technologyKey,
          effects.map((effect) => ({ effectKey: effect.effectKey, value: effect.value ?? undefined })),
        ]),
      ),
      uiTabToNodes: uiTabToNodes.uiTabToNodes ?? {},
      uiGroupsByKey: (uiGroups.uiGroups ?? {}) as Record<string, TechnologyUiGroupData>,
      usedUniqueIndexes: new Set(uniqueIndexes.uniqueIndexes ?? []),
      /** `resolveTechnologyLoc`: the text with `{{tr:}}` resolved, for the keys of every technology. */
      resolveTechnologyLoc: (locId: string): string | undefined => locs[locId],
    };
  };
  type TechnologySaveView = Awaited<ReturnType<typeof loadTechnologySaveView>>;
  const getTechnologySaveView = async (): Promise<TechnologySaveView | undefined> =>
    runTechnologyCall((handle) =>
      // Saves don't coalesce: each view is a distinct read, but it shares the technology build queue so a build cannot
      // replace the model halfway through the several backend queries. The handle is checked when this queued read
      // actually starts; a changed handle takes the one existing stale retry in `runTechnologyCall` outside the queue.
      technologyDataBuilds.run(`save-view:${++nextTechnologySaveViewId}`, async () => {
        if (technologyHandle !== handle)
          throw new TechnologyHandleChangedError("Technology model changed before save read");
        return loadTechnologySaveView(handle);
      }),
    );

  // --- Campaign map ----------------------------------------------------------
  /**
   * The map payload comes from the backend as JSON text (decorated over the Buildings model, images as `whmm://`
   * cached files) and travels to the renderer as text; the preload parses it, like the Buildings catalog.
   */
  ipcMain.handle("getEsfMap", async (_event, enabledMods: Mod[], campaignName?: string) => {
    try {
      // Everything the map reads of the app is read here, before the first await: the game, folder, pack names and
      // paths, localisation packs, mods, user data folder and the index request. The index is resolved once per call,
      // also when `runBuildingsCall` repeats the call.
      const capture = captureFeatureInputs(
        enabledMods,
        buildingsTablePathPrefixes((tableName) => resolveTable(tableName)),
        buildingsCoreCacheRelativePath,
      );
      if (!capture) throw new Error("The Warhammer 3 data folder is not configured.");
      const { game, dataFolder, request: indexRequest } = capture;
      const vanillaPackPaths = getMainVanillaPackPaths(indexRequest);
      const englishLocalizationPackPaths = getVanillaLocalisationPackPathsFor(
        indexRequest.packNames,
        capture.currentLanguage,
        dataFolder,
        true,
      );
      const sortedMods = capture.sortedMods;
      const cacheKey = getUnitViewerHandleKey(enabledMods);
      const { appVersion, userDataPath } = capture;
      const { arg: vanillaPackIndex } = await resolveMainVanillaPackIndex(indexRequest);
      const { payloadJson } = await runBuildingsCall(
        enabledMods,
        (handle) =>
          createMainCommands().esfMap(
            buildEsfMapArgs({
              game,
              dataFolder,
              vanillaPackPaths,
              englishLocalizationPackPaths,
              vanillaPackIndex,
              sortedMods,
              campaign: campaignName,
              buildingsSignature: handle.signature,
              iconGeneration: handle.iconGeneration,
              diplomacyIconUrls: handle.diplomacyIconUrls,
              appVersion,
              userDataPath,
            }),
          ),
        capture,
        cacheKey,
      );
      return esfMapResponseText(payloadJson);
    } catch (error) {
      console.log("getEsfMap failed:", error);
      return { success: false, error: error instanceof Error ? error.message : String(error) };
    }
  });

  // --- Buildings -------------------------------------------------------------

  const sendBuildingsDataRebuild = (isRebuilding: boolean) => {
    if (mainWindow.isDestroyed() || mainWindow.webContents.isDestroyed()) return;
    mainWindow.webContents.send("buildingsDataRebuild", isRebuilding);
  };

  /** Icon packs use the shared path cache only for its current game; cross-game reads stay request-local. */
  const getIconPacks = async (iconPackPaths: string[], game: SupportedGames = appData.currentGame) => {
    const loaded =
      appData.currentGame === game ? new Map(appData.packsData.map((pack) => [pack.path, pack])) : new Map();
    const packs: Pack[] = [];
    for (const packPath of iconPackPaths) {
      let pack = loaded.get(packPath);
      if (!pack) {
        // `appData.packsData` is keyed by path alone and may hold a pack parsed under another game's header rules.
        // Read this icon source with the build's captured game; append only if that game is still current afterward.
        try {
          pack = await readPackRegistered(packPath, {
            skipParsingTables: true,
            skipVanillaIndexCache: true,
            game,
          });
        } catch (error) {
          console.error("icon packs: skipping unreadable pack", packPath, error);
          continue;
        }
        if (appData.currentGame === game) appendPacksData(pack, undefined, false);
      }
      packs.push(pack);
    }
    return packs;
  };

  /**
   * Builds the same ability cards the skill tree uses, but for the effects on one ancillary.
   *
   * Skill data is normally loaded lazily by the skill-tree tab/window. Ancillaries can be opened
   * first, so make sure the shared skills core exists before asking it for the effect mappings. The
   * result is kept narrow: only this ancillary's effect keys and the icon URLs those cards need
   * cross the IPC boundary.
   */
  const getAncillaryAbilityTooltips = async (
    effectKeys: string[],
    enabledMods: Mod[],
  ): Promise<AncillaryAbilityTooltips | undefined> => {
    if (effectKeys.length === 0) return undefined;

    const skillsSignature = getSkillsDataHandleKey(enabledMods);
    if (!hasUsableSkillsHandle(skillsSignature)) {
      await getSkillsData(enabledMods);
    }
    if (!appData.skillsData || appData.lastSkillsDataSignature !== skillsSignature) return undefined;

    // An ancillary shows the abilities its effects grant, not the ones they only modify; the backend applies that.
    return runSkillsModelCall(async (handle) => {
      const tooltips = await createMainCommands().ancillaryAbilityTooltips({
        signature: handle.signature,
        effectKeys,
        iconGeneration: handle.iconGeneration,
      });
      await absorbPendingSkillsIcons(handle);
      return tooltips as AncillaryAbilityTooltips;
    });
  };

  /** One Buildings build at a time: the model in the backend is replaced by a build for other mods. */
  const buildingsBuilds = createSerializedBuilds();
  const buildBuildingsHandle = async (cacheKey: string, capture: FeatureCapture): Promise<BuildingsHandle> => {
    // The backend reads the startpos slot template rows itself (part of the model's signature) and caches them.
    const startpos = {
      dataFolder: capture.dataFolder,
      cachePath: startposSlotTemplatesCachePath(capture.userDataPath),
    };
    // The finished model on disk is asked first, with only the inputs its signature needs (no index work).
    const quick = await prepareFeatureInputs(capture, true);
    // The frame pack (ui2.pack) is part of the signature, so the pack list is needed even for the lookup.
    let result = await createMainCommands().buildingsBuild(
      buildBuildingsBuildArgs(
        { ...quick.inputs, vanillaPackPaths: getMainVanillaPackPaths(capture.request) },
        startpos,
        true,
      ),
    );
    let confirmation: number | undefined;
    if (!result.ready) {
      const full = await prepareFeatureInputs(capture, false);
      confirmation = full.confirmation;
      sendBuildingsDataRebuild(true);
      try {
        result = await createMainCommands().buildingsBuild(buildBuildingsBuildArgs(full.inputs, startpos));
      } finally {
        sendBuildingsDataRebuild(false);
      }
    }
    // The backend read the icon bytes (or took them from the model cache): no pack is opened here.
    const iconGeneration = registerIconAssets(
      Object.fromEntries(
        result.icons.map((icon) => [
          icon.path,
          {
            buffer: Buffer.from(icon.bytesBase64, "base64"),
            mimeType: getPackedFileMimeType(icon.path) || "image/png",
          },
        ]),
      ),
    );
    return {
      key: cacheKey,
      signature: result.signature,
      iconGeneration,
      degraded: degradedStateOf(result, confirmation, performance.now()),
      diplomacyIconUrls: Object.fromEntries(
        result.diplomacyIcons.map(({ key, path }) => [key, iconAssetUrl(iconGeneration, path)]),
      ) as EsfMapDiplomacyIconUrls,
    };
  };
  const ensureBuildingsHandle = async (
    enabledMods: Mod[],
    captured?: FeatureCapture,
    capturedKey?: string,
  ): Promise<BuildingsHandle> => {
    if ((captured?.game ?? appData.currentGame) !== "wh3")
      throw new Error("Buildings are available only for Warhammer 3");
    if (!(captured?.dataFolder ?? appData.gamesToGameFolderPaths.wh3.dataFolder))
      throw new Error("Warhammer 3 data folder is not configured");
    // The same inputs decide the model of every backend-built feature of the wh3 tabs. The key and the capture are made
    // in this tick, before anything is awaited or queued.
    const cacheKey = capturedKey ?? getUnitViewerHandleKey(enabledMods);
    const handle = await ensureFeatureHandle<BuildingsHandle>({
      key: cacheKey,
      current: () => buildingsHandle,
      queue: buildingsBuilds,
      preCaptured: captured,
      capture: () =>
        captured ??
        captureFeatureInputs(
          enabledMods,
          buildingsTablePathPrefixes((tableName) => resolveTable(tableName)),
          buildingsCoreCacheRelativePath,
        ),
      build: (capture) => buildBuildingsHandle(cacheKey, capture),
      store: (built) => {
        buildingsHandle = built;
      },
    });
    if (!handle) throw new Error("Warhammer 3 data folder is not configured");
    return handle;
  };
  /** Runs a call against the model for `enabledMods`; a model the backend lost is rebuilt once and the call repeated. */
  const runBuildingsCall = async <T>(
    enabledMods: Mod[],
    call: (handle: BuildingsHandle) => Promise<T>,
    captured?: FeatureCapture,
    capturedKey?: string,
  ): Promise<T> => {
    const handle = await ensureBuildingsHandle(enabledMods, captured, capturedKey);
    try {
      return await call(handle);
    } catch (error) {
      if (!isBuildingsModelGone(error)) throw error;
      if (buildingsHandle === handle) buildingsHandle = undefined;
      return call(await ensureBuildingsHandle(enabledMods, captured, capturedKey));
    }
  };

  /**
   * The schema each buildings table's rows have to be written with.
   *
   * The version matters: writing rows against a different one than the game's own table uses makes
   * the pack unreadable. Same choice `saveSkillsPack` makes - prefer the version the vanilla pack
   * carries, fall back to the newest the schema knows.
   */
  const getBuildingsTableSchemas = async (): Promise<Record<string, DBVersion>> => {
    const defaultTableVersions = await getDefaultTableVersionsForGame(appData.currentGame);
    const schemas: Record<string, DBVersion> = {};
    for (const tableName of BUILDINGS_TABLES) {
      const versions = DBNameToDBVersions[appData.currentGame][tableName];
      if (!versions || versions.length === 0) continue;
      const defaultVersion = defaultTableVersions?.[tableName];
      schemas[tableName] = versions.find((version) => version.version === defaultVersion) || versions[0];
    }
    return schemas;
  };

  /** The pending edits as the backend's `pendingRows`; `undefined` stays undefined (no validation, no overlay). */
  const toBuildingsPendingRows = (pendingEdits?: BuildingsEditState) => {
    if (!pendingEdits) return undefined;
    return Object.fromEntries(
      Object.entries(newRowsByTable(pendingEdits)).map(([table, rows]) => [
        table,
        rows.map((row) => ({ id: row.id, values: row.values, origin: row.origin })),
      ]),
    );
  };

  /** The catalog travels as the backend's JSON text, main's fields spliced in, parsed in the preload. */
  ipcMain.handle("getBuildingsCatalog", async (_event, enabledMods: Mod[], pendingEdits?: BuildingsEditState) => {
    try {
      const pendingRows = toBuildingsPendingRows(pendingEdits);
      const text = await runBuildingsCall(enabledMods, (handle) =>
        getMainBackend().command(
          "buildings_catalog",
          JSON.stringify({ signature: handle.signature, iconGeneration: handle.iconGeneration, pendingRows }),
          null,
        ),
      );
      const dataFolder = appData.gamesToGameFolderPaths.wh3.dataFolder ?? "";
      const catalogText = withBackendJsonFields(text, {
        dbPackPath: nodePath.join(dataFolder, gameToPackWithDBTablesName.wh3),
        tableSchemas: await getBuildingsTableSchemas(),
        moddersPrefix: appData.moddersPrefix,
      });
      return `{"success":true,"catalog":${catalogText}}`;
    } catch (error) {
      console.log("getBuildingsCatalog failed:", error);
      return { success: false, error: error instanceof Error ? error.message : String(error) };
    }
  });

  ipcMain.handle(
    "getBuildingsRegionView",
    async (
      _event,
      enabledMods: Mod[],
      query: BuildingsRegionQuery,
      pendingEdits?: BuildingsEditState,
    ): Promise<BuildingsRegionViewResponse> => {
      try {
        const pendingRows = toBuildingsPendingRows(pendingEdits);
        const { view, rowIssues } = await runBuildingsCall(enabledMods, (handle) =>
          createMainCommands().buildingsRegionView({
            signature: handle.signature,
            iconGeneration: handle.iconGeneration,
            query,
            pendingRows,
          }),
        );
        return { success: true, view, rowIssues: rowIssues ?? undefined } as BuildingsRegionViewResponse;
      } catch (error) {
        console.log("getBuildingsRegionView failed:", error);
        return { success: false, error: error instanceof Error ? error.message : String(error) };
      }
    },
  );
  ipcMain.handle(
    "getBuildingsCaiRows",
    async (
      _event,
      enabledMods: Mod[],
      chainKey: string,
      pendingEdits?: BuildingsEditState,
    ): Promise<BuildingsCaiRowsResponse> => {
      try {
        const pendingRows = toBuildingsPendingRows(pendingEdits);
        const { rowsByTable, superChain } = await runBuildingsCall(enabledMods, (handle) =>
          createMainCommands().buildingsCaiRows({ signature: handle.signature, chainKey, pendingRows }),
        );
        return { success: true, rowsByTable, superChain: superChain ?? undefined };
      } catch (error) {
        console.log("getBuildingsCaiRows failed:", error);
        return { success: false, error: error instanceof Error ? error.message : String(error) };
      }
    },
  );

  // --- Ancillaries -----------------------------------------------------------
  // The data lives in the backend (`ancillaries_build` / `_catalog` / `_detail`, docs/NATIVE.md S3d-1). Main keeps a
  // handle `{key, signature, iconGeneration}`, the pending rows conversion, the table schemas and the ability tooltips.
  type AncillariesHandle = { key: string; signature: string; iconGeneration: number; degraded: DegradedState };
  let ancillariesHandle: AncillariesHandle | undefined;
  /** One Ancillaries build at a time: the model in the backend is replaced by a build for other mods. */
  const ancillariesBuilds = createSerializedBuilds();
  const buildAncillariesHandle = async (cacheKey: string, capture: FeatureCapture): Promise<AncillariesHandle> => {
    // The finished model on disk is asked first, with only the inputs its signature needs (no index work).
    const quick = await prepareFeatureInputs(capture, true);
    let result = await createMainCommands().ancillariesBuild(buildAncillariesBuildArgs(quick.inputs, true));
    let confirmation: number | undefined;
    if (!result.ready) {
      const full = await prepareFeatureInputs(capture, false);
      confirmation = full.confirmation;
      result = await createMainCommands().ancillariesBuild(buildAncillariesBuildArgs(full.inputs));
    }
    // The backend read the icon bytes (or took them from the model cache): no pack is opened here.
    const iconGeneration = registerIconAssets(
      Object.fromEntries(
        result.icons.map((icon) => [
          icon.path,
          {
            buffer: Buffer.from(icon.bytesBase64, "base64"),
            mimeType: getPackedFileMimeType(icon.path) || "image/png",
          },
        ]),
      ),
    );
    return {
      key: cacheKey,
      signature: result.signature,
      iconGeneration,
      degraded: degradedStateOf(result, confirmation, performance.now()),
    };
  };
  const ensureAncillariesHandle = async (enabledMods: Mod[]): Promise<AncillariesHandle> => {
    if (appData.currentGame !== "wh3") throw new Error("Ancillaries are available only for Warhammer 3");
    if (!appData.gamesToGameFolderPaths.wh3.dataFolder) throw new Error("Warhammer 3 data folder is not configured");
    // The same inputs decide the model of every backend-built feature of the wh3 tabs. The key and the capture are made
    // in this tick, before anything is awaited or queued.
    const cacheKey = getUnitViewerHandleKey(enabledMods);
    const handle = await ensureFeatureHandle<AncillariesHandle>({
      key: cacheKey,
      current: () => ancillariesHandle,
      queue: ancillariesBuilds,
      capture: () =>
        captureFeatureInputs(
          enabledMods,
          ancillariesTablePathPrefixes((tableName) => resolveTable(tableName)),
          ancillariesCoreCacheRelativePath,
        ),
      build: (capture) => buildAncillariesHandle(cacheKey, capture),
      store: (built) => {
        ancillariesHandle = built;
      },
    });
    if (!handle) throw new Error("Warhammer 3 data folder is not configured");
    return handle;
  };
  /** Runs a call against the model for `enabledMods`; a model the backend lost is rebuilt once and the call repeated. */
  const runAncillariesCall = async <T>(
    enabledMods: Mod[],
    call: (handle: AncillariesHandle) => Promise<T>,
  ): Promise<T> => {
    const handle = await ensureAncillariesHandle(enabledMods);
    try {
      return await call(handle);
    } catch (error) {
      if (!isAncillariesModelGone(error)) throw error;
      if (ancillariesHandle === handle) ancillariesHandle = undefined;
      return call(await ensureAncillariesHandle(enabledMods));
    }
  };

  /**
   * The schema each ancillaries table's rows have to be written with.
   *
   * Same choice `getBuildingsTableSchemas` makes: prefer the version the vanilla pack carries, fall
   * back to the newest the schema knows. Writing rows against a different version than the game's
   * own table uses makes the pack unreadable.
   */
  const getAncillariesTableSchemas = async (): Promise<Record<string, DBVersion>> => {
    const defaultTableVersions = await getDefaultTableVersionsForGame(appData.currentGame);
    const schemas: Record<string, DBVersion> = {};
    for (const tableName of ANCILLARIES_TABLE_NAMES) {
      const versions = DBNameToDBVersions[appData.currentGame][tableName];
      if (!versions || versions.length === 0) continue;
      const defaultVersion = defaultTableVersions?.[tableName];
      schemas[tableName] = versions.find((version) => version.version === defaultVersion) || versions[0];
    }
    return schemas;
  };

  /** The pending edits as the backend's `pendingRows`; `undefined` stays undefined (no validation, no overlay). */
  const toAncillariesPendingRows = (pendingEdits?: AncillariesEditState) => {
    if (!pendingEdits) return undefined;
    return Object.fromEntries(
      Object.entries(ancillariesNewRowsByTable(pendingEdits)).map(([table, rows]) => [
        table,
        rows.map((row) => ({ id: row.id, values: row.values, origin: row.origin })),
      ]),
    );
  };

  ipcMain.handle("getAncillariesCatalog", async (_event, enabledMods: Mod[], pendingEdits?: AncillariesEditState) => {
    try {
      const pendingRows = toAncillariesPendingRows(pendingEdits);
      const text = await runAncillariesCall(enabledMods, (handle) =>
        getMainBackend().command(
          "ancillaries_catalog",
          JSON.stringify({ signature: handle.signature, iconGeneration: handle.iconGeneration, pendingRows }),
          null,
        ),
      );
      const dataFolder = appData.gamesToGameFolderPaths.wh3.dataFolder ?? "";
      // The catalog is large: it travels as the backend's JSON text, main's fields spliced in, parsed in the preload.
      const catalogText = withBackendJsonFields(text, {
        dbPackPath: nodePath.join(dataFolder, gameToPackWithDBTablesName.wh3),
        tableSchemas: await getAncillariesTableSchemas(),
        moddersPrefix: appData.moddersPrefix,
      });
      return `{"success":true,"catalog":${catalogText}}`;
    } catch (error) {
      console.log("getAncillariesCatalog failed:", error);
      return { success: false, error: error instanceof Error ? error.message : String(error) };
    }
  });

  ipcMain.handle(
    "getAncillariesDetail",
    async (
      _event,
      enabledMods: Mod[],
      key: string,
      pendingEdits?: AncillariesEditState,
    ): Promise<AncillariesDetailResponse> => {
      try {
        const pendingRows = toAncillariesPendingRows(pendingEdits);
        const { detail, rowIssues } = await runAncillariesCall(enabledMods, (handle) =>
          createMainCommands().ancillariesDetail({
            signature: handle.signature,
            iconGeneration: handle.iconGeneration,
            key,
            pendingRows,
          }),
        );
        let abilityTooltips: AncillaryAbilityTooltips | undefined;
        if (detail) {
          try {
            abilityTooltips = await getAncillaryAbilityTooltips(
              detail.effects.map((effect) => effect.effectKey),
              enabledMods,
            );
          } catch (error) {
            // Ability data is an enhancement to the ancillary card. A missing or malformed skill
            // table should not make the ancillary browser itself unavailable.
            console.log("getAncillaryAbilityTooltips failed:", error);
          }
        }
        return {
          success: true,
          detail: detail ? (abilityTooltips ? { ...detail, abilityTooltips } : detail) : undefined,
          rowIssues: rowIssues ?? undefined,
        } as AncillariesDetailResponse;
      } catch (error) {
        console.log("getAncillariesDetail failed:", error);
        return { success: false, error: error instanceof Error ? error.message : String(error) };
      }
    },
  );

  const activateGameForScan = (game: SupportedGames) => {
    appData.currentGame = game;
    setMainLoadOrderRules(appData.gameToConfig[game]);
    initializeAllSchemaForGame(game);
  };
  const publishCurrentGame = (game: SupportedGames) => {
    const payload: SetCurrentGamePayload = { game, ...appData.gameToConfig[game] };
    mainWindow?.webContents.send("setCurrentGame", payload);
  };
  // Each switch request is numbered when it starts; `lastActivated` is the newest one that activated a game.
  // A request that finds a later one already activated stops, so an old request cannot bring its game back.
  let switchRequests = 0;
  let lastActivated = 0;
  const setCurrentGame = async (newGame: SupportedGames, request = ++switchRequests): Promise<boolean> => {
    let didSwitchGame = false;
    let superseded = false;
    try {
      // Readers hold an open handle and only check the pack and schema when they open, so drop them
      // here: coming back to this game later should revalidate rather than serve what was true before.
      closeVanillaDbCacheReaders();
      // Every registered icon belongs to the game being left, and the features that registered them
      // register again when they rebuild for the new one.
      clearIconAssets();
      // The buildings data is cached under a signature that includes the game, so coming back here
      // would otherwise serve icon URLs built with a generation clearIconAssets has just dropped.
      console.log("Buildings cache: clearing in-memory cache because the game/folders changed", { game: newGame });
      buildingsHandle = undefined;
      // Same reasoning for Ancillaries: its icon URLs carry a generation clearIconAssets just
      // dropped, and its vanilla half is keyed on the game being left.
      ancillariesHandle = undefined;
      clearVisualsMemoryCache();
      if (!appData.gamesToGameFolderPaths[newGame]) {
        await getFolderPaths(log, newGame);
      }
      const dataFolder = appData.gamesToGameFolderPaths[newGame].dataFolder;
      const contentFolder = appData.gamesToGameFolderPaths[newGame].contentFolder;
      const gamePath = appData.gamesToGameFolderPaths[newGame].gamePath;
      if (!gamePath || !contentFolder || !dataFolder) {
        await getFolderPaths(log, newGame);
        if (appData.gamesToGameFolderPaths[newGame].contentFolder) {
          if (lastActivated > request) {
            superseded = true;
          } else {
            appData.packsData = [];
            appData.savesWatchedGame = undefined;
            console.log("Setting current game 1");
            lastActivated = request;
            activateGameForScan(newGame);
            await getAllMods();
          }
        }
      }
    } finally {
      let contentFolder = "",
        gamePath = "";
      if (superseded || lastActivated > request) {
        // A later request already activated its game.
      } else if (appData.gamesToGameFolderPaths[newGame].contentFolder) {
        contentFolder = appData.gamesToGameFolderPaths[newGame].contentFolder ?? "";
        gamePath = appData.gamesToGameFolderPaths[newGame].gamePath ?? "";
        console.log("Setting current game 2");
        lastActivated = request;
        activateGameForScan(newGame);
        await getAllMods();
        // The scan waited for the newest scan, which may belong to a later request.
        if (lastActivated === request) {
          console.log("SENDING setAppFolderPaths", gamePath, contentFolder);
          // mainWindow?.webContents.send("setCurrentGameNaive", newGame);
          mainWindow?.webContents.send("setAppFolderPaths", {
            ...appData.gamesToGameFolderPaths[newGame],
            gamePath: gamePath || "",
            contentFolder: contentFolder || "",
          } as GameFolderPaths);
          didSwitchGame = true;
        }
      } else {
        mainWindow?.webContents.send("requestGameFolderPaths", newGame);
      }
    }
    return didSwitchGame;
  };
  /** Switches and, if this request is still the last to activate, tells the window (checked where it is sent). */
  const switchToGame = async (game: SupportedGames) => {
    const request = ++switchRequests;
    const didSwitchGame = await setCurrentGame(game, request);
    // Until the requested game's folders are configured, main and renderer both remain on the old
    // game. A folder selection completes the switch.
    if (didSwitchGame && lastActivated === request) publishCurrentGame(game);
  };
  const refreshModsIfFoldersValid = async (requestedGame: SupportedGames | undefined) => {
    await switchToGame(requestedGame || appData.currentGame);
  };
  const setLastGameUpdateTimeUsingAppManifest = async (game: SupportedGames) => {
    try {
      const timeOfLastGameUpdate = await getLastUpdated();
      if (timeOfLastGameUpdate && appData.currentGame === game) {
        mainWindow?.webContents.send("setDataModLastChangedLocal", parseInt(String(timeOfLastGameUpdate)) * 1000);
      }
    } catch (e) {
      console.log(e);
    }
  };
  const fetchGameUpdates = async (game: SupportedGames) => {
    try {
      if (game != "wh3") return await setLastGameUpdateTimeUsingAppManifest(game);
      const res = await fetch(
        `https://raw.githubusercontent.com/Shazbot/WH3-Mod-Manager/tw_updates/tw_updates/wh3.json`,
        { signal: AbortSignal.timeout(15_000) },
      );
      // eslint-disable-next-line prefer-const
      let gameUpdates = (await res.json()) as GameUpdateData[];
      // if (isDev) {
      //   gameUpdates = JSON.parse(fsdumb.readFileSync("./test/wh3.json", "utf-8")) as GameUpdateData[];
      // }
      appData.gameUpdates = gameUpdates;
      console.log("gameUpdates", gameUpdates);
      gameUpdates.sort((a, b) => parseInt(b.timestamp) - parseInt(a.timestamp));
      if (gameUpdates[0] && appData.currentGame === game) {
        mainWindow?.webContents.send("setDataModLastChangedLocal", parseInt(gameUpdates[0].timestamp) * 1000);
      }
    } catch (e) {
      console.log(e);
    }
  };
  const removeMod = async (mainWindow: BrowserWindow, modPath: string) => {
    mainWindow?.webContents.send("removeMod", modPath);
  };
  const isPathInsideFolder = (filePath: string, folderPath: string) => {
    const relativePath = nodePath.relative(folderPath, filePath);
    return relativePath !== "" && !relativePath.startsWith("..") && !nodePath.isAbsolute(relativePath);
  };
  /** The game and folders a handler started with; it is valid while the app still has them. */
  const captureScope = () => {
    const game = appData.currentGame;
    const folders = appData.gamesToGameFolderPaths[game];
    const dataFolder = folders?.dataFolder;
    const contentFolder = folders?.contentFolder;
    const customModFolders = [...(folders?.customModFolders ?? [])];
    const customKey = JSON.stringify(customModFolders.map((folder) => folder.path));
    return {
      game,
      dataFolder,
      contentFolder,
      customModFolders,
      isValid: () => {
        const now = appData.gamesToGameFolderPaths[game];
        return (
          appData.currentGame === game &&
          now?.dataFolder === dataFolder &&
          now?.contentFolder === contentFolder &&
          JSON.stringify((now?.customModFolders ?? []).map((folder) => folder.path)) === customKey
        );
      },
    };
  };
  const toPackHeaderData = (header: NativePackHeaderData): PackHeaderData => {
    const { loadOrderRulesFileName, ...rest } = header;
    return loadOrderRulesFileName == null ? rest : { ...rest, loadOrderRulesFileName };
  };
  type EventScope = ReturnType<typeof captureScope>;
  const getMod = async (mainWindow: BrowserWindow, modPath: string, scope: EventScope) => {
    let mod: Mod | undefined;
    try {
      const game = scope.game;
      const gameFolderPaths = scope;
      const source: ScanSource | undefined = gameFolderPaths.dataFolder
        ? { game, contentFolder: gameFolderPaths.contentFolder ?? "", dataFolder: gameFolderPaths.dataFolder }
        : undefined;
      const customFolder = (gameFolderPaths.customModFolders || []).find((folder) =>
        isPathInsideFolder(modPath, folder.path),
      );
      if (gameFolderPaths.dataFolder && isPathInsideFolder(modPath, gameFolderPaths.dataFolder)) {
        mod = await getDataMod(modPath, log, undefined, source);
      } else if (customFolder) {
        mod = await getCustomMod(modPath, customFolder.id, log);
      } else if (gameFolderPaths.contentFolder && isPathInsideFolder(modPath, gameFolderPaths.contentFolder)) {
        const modSubfolderName = nodePath.basename(nodePath.dirname(modPath));
        console.log("looking for ", modSubfolderName);
        mod = await getContentModInFolder(modSubfolderName, log, undefined, undefined, {
          game,
          contentFolder: gameFolderPaths.contentFolder,
          dataFolder: gameFolderPaths.dataFolder ?? "",
        });
      } else {
        console.log("looking for DATA MOD: ", modPath);
        mod = await getDataMod(modPath, log, undefined, source);
      }
    } catch (e) {
      console.log(e);
    }
    return mod;
  };
  const removePackFromCollisions = (packPath: string) => {
    if (appData.compatData) {
      appData.compatData.packTableCollisions = removeFromPackTableCollisions(
        appData.compatData.packTableCollisions,
        nodePath.basename(packPath),
      );
      appData.compatData.packFileCollisions = removeFromPackFileCollisions(
        appData.compatData.packFileCollisions,
        nodePath.basename(packPath),
      );
    }
  };
  // The three handlers below take the scope they start with (their caller's, when nested) and stop publishing
  // once the app no longer has that game and those folders.
  const onNewPackFound = async (path: string, fromWatcher = false, scope = captureScope()) => {
    if (!mainWindow) return;
    mainWindow.webContents.send("handleLog", "MOD ADDED: " + path);
    console.log("MOD ADDED: " + path);
    const mod = await getMod(mainWindow, path, scope);
    if (!scope.isValid()) return;
    if (mod) {
      try {
        const packHeaderData = await readPackHeaderCached(mod.path);
        if (!scope.isValid()) return;
        mod.isMovie = packHeaderData.isMovie;
        mod.hasStartpos = packHeaderData.hasStartpos;
        mod.dependencyPacks = packHeaderData.dependencyPacks;
        await savePackHeaderCache();
      } catch (error) {
        if (error instanceof Error) log(error.message);
      }
      if (!scope.isValid()) return;
      // Keep main's list current until the renderer's next saveConfig; isKnownUnchangedPack reads it.
      // Only the disk stats are refreshed: the renderer owns fields like isEnabled.
      const modKey = packPathKey(mod.path);
      const knownMod = appData.allMods.find((iterMod) => packPathKey(iterMod.path) === modKey);
      if (knownMod) {
        knownMod.lastChangedLocal = mod.lastChangedLocal;
        knownMod.size = mod.size;
      } else {
        appData.allMods.push(mod);
      }
      mainWindow?.webContents.send("addMod", mod);
      // we get onNewPackFound called by the data watcher if it's a symlink on app launch, ignore that case
      if (!fromWatcher || !mod.isSymbolicLink) {
        mainWindow?.webContents.send("addToast", {
          type: "success",
          messages: ["loc:addedMod", mod.name],
          startTime: Date.now(),
        } as Toast);
      }
      if (
        isWorkshopMod(mod) &&
        appData.modsToResubscribeTo.some((item) => item.game === scope.game && item.workshopId === mod.workshopId)
      ) {
        appData.modsToResubscribeTo = appData.modsToResubscribeTo.filter(
          (item) => !(item.game === scope.game && item.workshopId === mod.workshopId),
        );
        if (appData.modsToResubscribeTo.length > 0) {
          // Re-resolved against the current game's list when it runs; other games' items are dropped there.
          forceResubscribeMods(appData.modsToResubscribeTo.map((item) => ({ workshopId: item.workshopId })));
        }
      }
    }
  };
  const onPackDeleted = async (path: string, isDeletedFromContent = false, scope = captureScope()) => {
    const { game, dataFolder } = scope;
    await invalidateCachedPackData(path);
    if (!scope.isValid()) return;
    const deletedKey = packPathKey(path);
    appData.allMods = appData.allMods.filter((mod) => packPathKey(mod.path) !== deletedKey);
    if (!mainWindow) return;
    mainWindow.webContents.send("handleLog", "MOD REMOVED: " + path);
    console.log("MOD REMOVED: " + path);
    await removeMod(mainWindow, path);
    if (!scope.isValid()) return;
    if (isDeletedFromContent && dataFolder) {
      try {
        const potentialSymlinkDataPath = nodePath.join(dataFolder, nodePath.basename(path));
        // Synchronous from this check to the unlink: after a switch the link of that name is another game's.
        if (appData.currentGame !== game || appData.gamesToGameFolderPaths[game].dataFolder !== dataFolder) return;
        // Only a link that points at the deleted pack goes; a link of that name to another pack stays.
        const outcome = removeDataLinkPointingAt(dataFolder, path);
        if (outcome.ok) await removeMod(mainWindow, path);
        else console.log(`data link ${potentialSymlinkDataPath} kept: ${outcome.reason}`);
      } catch (e) {
        console.log("deleted content pack doesn't have a symbolic link in data");
        console.log(e);
      }
    }
    if (!scope.isValid()) return;
    removePackFromCollisions(path);
  };
  // chokidar 6 reports events for packs that did not change (e.g. a read updating the
  // last-access time on Windows); chokidar 3 filtered these. Mod stats come from lstat.
  const isKnownUnchangedPack = async (path: string) => {
    const key = packPathKey(path);
    const known = appData.allMods.find((mod) => packPathKey(mod.path) === key);
    if (!known || known.lastChangedLocal === undefined || known.size < 0) return false;
    try {
      const stats = await fs.promises.lstat(path);
      return stats.size === known.size && stats.mtimeMs === known.lastChangedLocal;
    } catch {
      return false;
    }
  };
  const onPackChangedOnDisk = async (path: string, fromWatcher = false, scope = captureScope()) => {
    if (await isKnownUnchangedPack(path)) return;
    if (!scope.isValid()) return;
    optimizerPackChanged(path);
    await onPackDeleted(path, false, scope);
    if (!scope.isValid()) return;
    const changedPathKey = await physicalPackPathKey(path);
    const openViewerPackPath = await (async () => {
      for (const openPath of appData.openViewerPackPaths) {
        if ((await physicalPackPathKey(openPath)) === changedPathKey) return openPath;
      }
      return undefined;
    })();
    if (!scope.isValid()) return;
    // A workshop content pack may be open through its Data-folder symlink. Invalidate that alias
    // too so a later viewer read cannot reuse its retained index.
    if (openViewerPackPath && packPathKey(openViewerPackPath) !== packPathKey(path)) {
      await invalidateCachedPackData(openViewerPackPath);
    }
    if (!scope.isValid()) return;
    if (openViewerPackPath && !(await isRecentProgrammaticPackWrite(path))) {
      if (!scope.isValid()) return;
      windows.viewerWindow?.webContents.send("viewerPackChangedOnDisk", openViewerPackPath);
    }
    // Also after the recent-write check, whichever way it went.
    if (!scope.isValid()) return;
    await onNewPackFound(path, fromWatcher, scope);
  };
  // Everything after the first await uses the run's saved game and stops once the run is no longer current,
  // so only the newest run publishes.
  const runModScan = async (run: ScanRun) => {
    const game = run.game;
    const timeStartedFetchingSubbedIds = Date.now();
    let subscribedIdsSettled = false;
    let subscribedIds: string[] = [];
    try {
      const child = fork(nodePath.join(__dirname, "sub.js"), [gameToSteamId[game], "getSubscribedIds"], {});
      child.on("message", (workshopIds: string[]) => {
        subscribedIds = workshopIds;
        subscribedIdsSettled = true;
        console.log("getSubscribedIds returned:", workshopIds);
      });
      // Steam not running makes the child exit without a message; that is an answer too.
      child.on("exit", () => {
        subscribedIdsSettled = true;
      });
      child.on("error", () => {
        subscribedIdsSettled = true;
      });
    } catch (e) {
      console.log(e);
      subscribedIdsSettled = true;
    }
    let firstScan: Mod[] | undefined;
    try {
      let mods = await getMods(log);
      firstScan = mods;
      while (Date.now() - timeStartedFetchingSubbedIds < 5000 && !subscribedIdsSettled && run.isCurrent()) {
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
      if (!run.isCurrent()) return;
      appData.subscribedModIds = subscribedIds;
      console.log("before subscription filter:", mods.length);
      // for (const mod of mods) {
      //   if (!mod.isInData && !appData.subscribedModIds.includes(mod.workshopId)) console.log(mod.workshopId);
      // }
      if (appData.subscribedModIds.length != 0) {
        mods = mods.filter((mod) => !isWorkshopMod(mod) || appData.subscribedModIds.includes(mod.workshopId));
      }
      console.log("after subscription filter:", mods.length);
      appData.allMods = mods;
      mainWindow?.webContents.send("modsPopulated", mods);
      for (const callback of run.takeImportCallbacks()) await callback();
      if (!run.isCurrent()) return;
      const packHeadersToSend: PackHeaderData[] = [];
      const modLoadOrderRules: Record<string, LoadOrderRule[]> = {};
      const nativeCommands = packMetadataNative.commands();
      if (nativeCommands) {
        try {
          const result = await nativeCommands.packHeadersScan({
            game,
            userDataPath: packMetadataNative.userDataPath(),
            paths: mods.filter((mod) => !!mod?.path).map((mod) => mod.path),
          });
          if (!run.isCurrent()) return;
          for (const header of result.headers) {
            if (header.isMovie || header.hasStartpos || header.dependencyPacks.length > 0)
              packHeadersToSend.push(toPackHeaderData(header));
          }
          const rulesByPath = new Map(result.loadOrderRules.map((item) => [item.path, item.rules]));
          for (const mod of mods) {
            const rules = rulesByPath.get(mod.path);
            if (rules?.length) modLoadOrderRules[mod.name] = rules;
          }
        } catch (error) {
          console.error("Native pack header scan failed:", error);
          if (!run.isCurrent()) return;
        }
      } else {
        await forEachWithConcurrency(mods, 4, async (mod) => {
          if (!run.isCurrent()) return;
          try {
            if (mod == null || mod.path == null) {
              console.error("MOD OR MOD PATH IS NULL");
              return;
            }
            const packHeaderData = await readPackHeaderCached(mod.path);
            if (packHeaderData.isMovie || packHeaderData.hasStartpos || packHeaderData.dependencyPacks.length > 0)
              packHeadersToSend.push(packHeaderData);

            // The header scan already told us whether this pack has rules, so only the few that do
            // get opened again.
            if (packHeaderData.hasLoadOrderRules) {
              const rules = await readModLoadOrderRulesCached(mod.path, mod.name, packHeaderData);
              if (rules.length > 0) modLoadOrderRules[mod.name] = rules;
            }
          } catch (e) {
            if (e instanceof Error) {
              log(e.message);
            }
          }
        });
      }
      if (!run.isCurrent()) return;
      mainWindow?.webContents.send("setPackHeaderData", packHeadersToSend);
      appData.modLoadOrderRules = modLoadOrderRules;
      refreshMainLoadOrderRules();
      mainWindow?.webContents.send("setModLoadOrderRules", modLoadOrderRules);
      await savePackHeaderCache();
      if (!run.isCurrent()) return;
      if (appData.savesWatchedGame !== game) {
        appData.savesWatchedGame = game;
        getSaveFiles()
          .then(async (saves) => {
            await setupSavesWatcher((saves) => mainWindow?.webContents.send("savesPopulated", saves));
            mainWindow?.webContents.send("savesPopulated", saves);
          })
          .catch();
      }
      const dataFolder = appData.gamesToGameFolderPaths[game].dataFolder;
      if (dataFolder) {
        for (const vanillaPackData of gameToVanillaPacksData[game]) {
          const baseVanillaPackName = vanillaPackData.name;
          const dataPackPath = nodePath.join(dataFolder, baseVanillaPackName);
          const dataMod: Mod = {
            humanName: "",
            name: baseVanillaPackName,
            path: dataPackPath,
            imgPath: "",
            workshopId: "",
            isEnabled: true,
            modDirectory: `${dataFolder}`,
            isInData: true,
            lastChanged: undefined,
            loadOrder: undefined,
            author: "",
            isDeleted: false,
            isMovie: false,
            size: 0,
            isSymbolicLink: false,
            tags: ["mod"],
          };
          if (appData.packsData.every((iterPack) => iterPack.path != dataPackPath)) {
            let vanillaStat: { size: number; mtimeMs: number } | null = null;
            try {
              vanillaStat = await fs.promises.stat(dataPackPath);
            } catch {
              // pack doesn't exist, skip
            }
            if (!run.isCurrent()) return;
            const cachedPackIndex = vanillaStat ? await getCurrentVanillaPackIndex(dataPackPath) : undefined;
            if (!run.isCurrent()) return;
            let packedFileNames: string[];
            if (cachedPackIndex) {
              console.log("VANILLA PACK CACHE HIT:", dataPackPath);
              packedFileNames = cachedPackIndex.packedFiles.map((packedFile) => packedFile.name);
            } else {
              console.log("READING DATA PACK");
              const dataPackData = await readPackRegistered(dataMod.path, {
                skipParsingTables: true,
              });
              if (!run.isCurrent()) return;
              if (dataPackData) {
                appData.vanillaPacks.push(dataPackData);
                if (appData.packsData.every((iterPack) => iterPack.path != dataPackData.path)) {
                  appendPacksData(dataPackData);
                }
                packedFileNames = dataPackData.packedFiles.map((pf) => pf.name);
              } else {
                packedFileNames = [];
              }
            }
            if (cachedPackIndex) {
              // Reconstruct the pack from cached index metadata without reopening or reparsing it.
              const reconstructedPack: Pack = {
                name: baseVanillaPackName,
                path: dataPackPath,
                packedFiles: cachedPackIndex.packedFiles,
                packHeader: cachedPackIndex.packHeader,
                lastChangedLocal: cachedPackIndex.lastChangedLocal,
                size: cachedPackIndex.size,
                readTables: [],
                dependencyPacks: cachedPackIndex.dependencyPacks,
              };
              appData.vanillaPacks.push(reconstructedPack);
              if (appData.packsData.every((iterPack) => iterPack.path != dataPackPath)) {
                appendPacksData(reconstructedPack);
              }
            }
            const vanillaDBFileNames = packedFileNames.flatMap((name) => {
              const dbName = parseLiveDBTablePath(name)?.dbName;
              return dbName ? [dbName] : [];
            });
            if (vanillaDBFileNames.length > 0) {
              appData.vanillaPacksDBFileNames = Array.from(
                new Set([...appData.vanillaPacksDBFileNames, ...vanillaDBFileNames]).values(),
              );
            }
          }
        }
        if (!run.isCurrent()) return;
        const manifestPackNames = [...appData.allVanillaPackNames];
        const manifestNamesLower = new Set(manifestPackNames.map((name) => name.toLowerCase()));
        const dataPackNames = gameToVanillaPacksData[game]
          .map(({ name }) => name)
          .filter((name) => manifestNamesLower.has(name.toLowerCase()));
        const nativeCache =
          dataFolder && !shouldUseVanillaPackFilesCacheWriter()
            ? await ensureNativeVanillaPackFilesCache({
                game,
                dataFolder,
                packNames: manifestPackNames,
                packPaths: dataPackNames
                  .map((name) => nodePath.join(dataFolder, name))
                  .filter((packPath) => fs.existsSync(packPath)),
                shouldCancel: () => !run.isCurrent(),
              })
            : undefined;
        if (!nativeCache) await saveVanillaPackFilesCache();
        else if (nativeCache.result.status === "failed") {
          console.warn("Could not ensure vanilla data pack files cache:", nativeCache.result.detail);
        }
        if (!run.isCurrent()) return;
        appData.vanillaPacksDBFileNames.sort((a, b) => collator.compare(a, b));
        // A network fetch: don't hold the Workshop update check and the folder watchers behind it.
        void fetchGameUpdates(game);
      }
      if (!run.isCurrent()) return;
      try {
        const workshopUpdateChild = fork(
          nodePath.join(__dirname, "sub.js"),
          [
            gameToSteamId[game],
            "checkState",
            mods
              .filter(
                (mod) => isWorkshopMod(mod) && !isNaN(Number(mod.workshopId)) && !isNaN(parseFloat(mod.workshopId)),
              )
              .map((mod) => mod.workshopId)
              .join(";"),
          ],
          {},
        );
        let receivedWorkshopUpdateResult = false;
        workshopUpdateChild.on("message", (message: WorkshopUpdateCheckMessage) => {
          // Another game's results are not shown, but only a newer scan of the same game still gets them.
          const isSameGame = appData.currentGame === game;
          if (isSameGame) mainWindow.webContents.send("workshopUpdateCheck", message);
          if (message.type === "started") return;
          if (message.type === "progress") return;

          receivedWorkshopUpdateResult = true;
          if (!isSameGame || message.items.length === 0) return;

          for (const item of message.items) {
            const mod = mods.find((iterMod) => isWorkshopMod(iterMod) && iterMod.workshopId === item.workshopId);
            const progress =
              item.downloadedBytes == null ? "unavailable" : `${item.downloadedBytes}/${item.totalBytes ?? "unknown"}`;
            log(
              `[Workshop update check] mod=${mod?.humanName || mod?.name || "unknown"}` +
                ` id=${item.workshopId}` +
                ` status=${item.status}` +
                ` initialState=${item.initialState}` +
                ` finalState=${item.finalState}` +
                ` requestAccepted=${item.requestAccepted}` +
                ` retryAccepted=${item.retryAccepted ?? "not-needed"}` +
                ` installTimestampBefore=${item.installTimestampBefore ?? "unavailable"}` +
                ` installTimestampAfter=${item.installTimestampAfter ?? "unavailable"}` +
                ` progress=${progress}` +
                (item.error ? ` error=${item.error}` : ""),
            );
          }
        });
        workshopUpdateChild.once("error", (error) => {
          log(`[Workshop update check] child process error: ${error.message}`);
        });
        workshopUpdateChild.once("exit", (code, signal) => {
          if (!receivedWorkshopUpdateResult) {
            log(`[Workshop update check] child exited without a final result (code=${code}, signal=${signal})`);
          }
        });
      } catch (e) {
        console.log(e);
      }
    } catch (err) {
      console.log(err);
    }
    if (!run.isCurrent()) return;
    // The old set leaves the owner before it is awaited, so a late close can never touch a newer set.
    const previousWatchers = watcherOwner.take();
    if (previousWatchers) await watcherOwner.close(previousWatchers);
    if (!run.isCurrent()) return;
    const folders = appData.gamesToGameFolderPaths[game];
    const dataFolder = folders.dataFolder;
    const contentFolder = folders.contentFolder;
    if (!contentFolder || !dataFolder) return;
    // From here to the install there is no await: the checks above still hold and no other run can create a set.
    const customFolders = folders.customModFolders || [];
    const existingCustomFolders = customFolders.filter((folder) => fsExtra.existsSync(folder.path));
    const dataFolders = [dataFolder, nodePath.join(dataFolder, "modding")].filter(fsExtra.existsSync);
    const set = watcherOwner.create(
      game,
      dataFolder,
      contentFolder,
      customFolders.map((folder) => folder.path),
    );
    // Events count only while this set is the live one and the app is still on its game and folders.
    const isLive = () => watcherOwner.isLive(set);
    const isIgnoredInModFolder = (path: string, stats?: fs.Stats) =>
      /whmm_backups/.test(path) || (!!stats && !stats.isDirectory() && !path.endsWith(".pack"));
    const isIgnoredInContentFolder = (path: string, stats?: fs.Stats) =>
      /whmm_backups/.test(path) ||
      (!!stats && !stats.isDirectory() && !path.endsWith(".pack") && !isLegacyWorkshopBin(path));
    try {
      console.log("content folder:", contentFolder);
      set.watchers.push(
        watchFiles(
          contentFolder,
          {
            depth: 1,
            ignoreInitial: true,
            filters: CONTENT_FOLDER_FILTERS,
            awaitWriteFinish: {
              stabilityThreshold: 2000,
              pollInterval: 100,
            },
          },
          isIgnoredInContentFolder,
        )
          .on("error", logWatcherError("content"))
          .on("add", async (path) => {
            if (!isLive()) return;
            const scope = captureScope();
            console.log("NEW CONTENT ADD", path);
            if (isLegacyWorkshopBin(path)) {
              // the created .pack link fires its own add event
              await ensureLegacyWorkshopPack(nodePath.dirname(path), nodePath.basename(nodePath.dirname(path)), log);
              return;
            }
            if (await isKnownUnchangedPack(path)) return;
            if (!scope.isValid()) return;
            await onNewPackFound(path, false, scope);
          })
          .on("unlink", async (path) => {
            if (!isLive()) return;
            const scope = captureScope();
            console.log("NEW CONTENT UNLINK", path);
            if (isLegacyWorkshopBin(path)) return;
            await onPackDeleted(path, true, scope);
          })
          .on("change", async (path) => {
            if (!isLive()) return;
            const scope = captureScope();
            console.log("NEW CONTENT CHANGE", path);
            if (isLegacyWorkshopBin(path)) return;
            await onPackChangedOnDisk(path, false, scope);
          }),
      );
      const downloadsFolder = contentFolder
        .replaceAll("\\", "/")
        .replaceAll("//", "/")
        .replace("/content/", "/downloads/");
      console.log("downloads folder:", downloadsFolder);
      set.watchers.push(
        watchFiles(
          downloadsFolder,
          {
            depth: 1,
            ignoreInitial: true,
            awaitWriteFinish: true,
            filters: MOD_FOLDER_FILTERS,
          },
          isIgnoredInModFolder,
        )
          .on("error", logWatcherError("downloads"))
          .on("add", async (path) => {
            if (!isLive()) return;
            console.log("NEW DOWNLOADS ADD", path);
            fork(nodePath.join(__dirname, "sub.js"), [gameToSteamId[set.game], "justRun"], {});
          })
          .on("unlink", async (path) => {
            console.log("NEW DOWNLOADS UNLINK", path);
          }),
      );
      // Vanilla packs are never mods. chokidar 6 can emit "add" for files that already exist
      // (a raw rename during its initial scan bypasses ignoreInitial), and a game update would
      // emit "change"; either would otherwise list the vanilla pack as a mod.
      const resolvedDataFolder = nodePath.resolve(dataFolder);
      const isVanillaDataPack = (path: string) =>
        appData.currentGame === set.game &&
        appData.allVanillaPackNames.has(nodePath.basename(path)) &&
        nodePath.resolve(nodePath.dirname(path)) === resolvedDataFolder;
      set.watchers.push(
        watchFiles(
          dataFolders,
          {
            depth: 0,
            ignoreInitial: true,
            awaitWriteFinish: true,
            followSymlinks: false,
            filters: MOD_FOLDER_FILTERS,
          },
          (path: string, stats?: fs.Stats) => isIgnoredInModFolder(path, stats) || isVanillaDataPack(path),
        )
          .on("error", logWatcherError("data"))
          .on("add", async (path) => {
            if (!isLive()) return;
            const scope = captureScope();
            console.log("dataWatcher add:", path);
            if (await isKnownUnchangedPack(path)) return;
            if (!scope.isValid()) return;
            await onNewPackFound(path, true, scope);
          })
          .on("unlink", async (path) => {
            if (!isLive()) return;
            const scope = captureScope();
            await onPackDeleted(path, false, scope);
          })
          .on("change", async (path) => {
            if (!isLive()) return;
            const scope = captureScope();
            console.log("data pack changed:", path);
            console.log("dataWatcher change:", path);
            await onPackChangedOnDisk(path, false, scope);
          }),
      );
      if (existingCustomFolders.length > 0) {
        const customFolderPaths = existingCustomFolders.map((folder) => folder.path);
        set.watchers.push(
          watchFiles(
            customFolderPaths,
            {
              depth: 1,
              ignoreInitial: true,
              awaitWriteFinish: true,
              followSymlinks: false,
              filters: MOD_FOLDER_FILTERS,
            },
            isIgnoredInModFolder,
          )
            .on("error", logWatcherError("custom mod folders"))
            .on("add", async (path) => {
              if (!isLive()) return;
              const scope = captureScope();
              if (await isKnownUnchangedPack(path)) return;
              if (!scope.isValid()) return;
              await onNewPackFound(path, true, scope);
            })
            .on("unlink", async (path) => {
              if (!isLive()) return;
              const scope = captureScope();
              await onPackDeleted(path, false, scope);
            })
            .on("change", async (path) => {
              if (!isLive()) return;
              const scope = captureScope();
              await onPackChangedOnDisk(path, true, scope);
            }),
        );
      }
      // Content, data and custom folders hold the mods, so only they are waited for: the downloads folder
      // (index 1) holds none and may not exist.
      const ready = watcherOwner.whenReady(
        set,
        set.watchers.filter((_, index) => index !== 1),
      );
      watcherOwner.install(set);
      if (firstScan) void checkForMissedChanges(run, set, firstScan, ready);
    } catch (e) {
      // Nothing of a half-built set stays open.
      void watcherOwner.close(set);
      throw e;
    }
  };
  const getAllMods = (afterModsPopulated?: () => void | Promise<void>) => scanRuns.run(afterModsPopulated, runModScan);
  /**
   * Once, after the watchers of a new set are ready: lists the mods again and handles what the first scan missed,
   * because the watchers ignore what existed when they started and the scan can be older than a change.
   * Compared against the first scan before the subscription filter, so a filtered pack is never added back.
   */
  const checkForMissedChanges = async (run: ScanRun, set: WatcherSet, firstScan: Mod[], ready: Promise<boolean>) => {
    try {
      if (!(await ready)) return;
      const isStillValid = () => run.isCurrent() && watcherOwner.isLive(set);
      if (!isStillValid()) return;
      const scope = captureScope();
      const secondScan = await getMods(log);
      const first = new Map(firstScan.map((mod) => [packPathKey(mod.path), mod]));
      const second = new Map(secondScan.map((mod) => [packPathKey(mod.path), mod]));
      const isListed = (key: string) => appData.allMods.some((mod) => packPathKey(mod.path) === key);
      for (const [key, mod] of second) {
        if (!isStillValid()) return;
        const before = first.get(key);
        if (!before) {
          if (await isKnownUnchangedPack(mod.path)) continue;
          if (!isStillValid()) return;
          await onNewPackFound(mod.path, true, scope);
        } else if ((before.size !== mod.size || before.lastChangedLocal !== mod.lastChangedLocal) && isListed(key)) {
          await onPackChangedOnDisk(mod.path, true, scope);
        }
      }
      for (const [key, mod] of first) {
        if (second.has(key)) continue;
        if (!isStillValid()) return;
        if (!isListed(key)) continue;
        try {
          await fs.promises.lstat(mod.path);
          continue;
        } catch (error) {
          if ((error as NodeJS.ErrnoException).code !== "ENOENT") continue;
        }
        // Never with isDeletedFromContent: this check must not delete a symbolic link.
        if (isStillValid() && isListed(key)) await onPackDeleted(mod.path, false, scope);
      }
    } catch (error) {
      console.log("Mod list check after the watchers started failed:", error);
    }
  };
  const reportConfigProblem = (messages: string[]) => {
    for (const message of messages) mainWindow?.webContents.send("handleLog", message);
    mainWindow?.webContents.send("addToast", {
      type: "warning",
      messages,
      startTime: Date.now(),
    } as Toast);
  };
  setAppConfigErrorReporter(reportConfigProblem);
  const readConfig = async (): Promise<ConfigForRenderer> => {
    try {
      // readAppConfig has already migrated anything older than the current config version
      let result: Awaited<ReturnType<typeof readAppConfig>>;
      try {
        result = await readAppConfig();
      } catch (error) {
        // Not one of the classified results: treat it like unreadable so a bad read can never lead to overwriting the file.
        const message = error instanceof Error ? error.message : String(error);
        blockAppConfigWrites(`reading the app config failed unexpectedly: ${message}`);
        reportConfigProblem([
          `Could not read the app config: ${message}`,
          "Starting with default settings. Saving the config is turned off for this session so the file is not overwritten. Fix the problem and restart WHMM.",
        ]);
        throw error;
      }
      if (result.status !== "ok") {
        // Either way the renderer gets the first-run flow ("failedReadingConfig"); only the message differs.
        if (result.status === "unreadable") {
          reportConfigProblem([
            `Could not read the app config ${result.path}: ${result.error}`,
            "Starting with default settings. Saving the config is turned off for this session so the file is not overwritten. Fix the problem and restart WHMM.",
          ]);
        } else if (result.status === "invalid") {
          reportConfigProblem([
            `The app config ${result.path} is not valid: ${result.error}`,
            `A copy was saved to ${result.backupPath}. Starting with default settings.`,
          ]);
        }
        throw new Error(`App config unavailable (${result.status})`);
      }
      const appState = result.config;
      if (!appData.hasReadConfig) {
        // No separate "justRun" helper: getAllMods runs right after this and its getSubscribedIds helper
        // connects to Steam too, which is what nudges the Workshop into downloading mods.
        setStartingConfig(appState);
      }
      appData.gamesToGameFolderPaths = appState.gameFolderPaths;
      for (const game of supportedGames) {
        const folderPaths = appData.gamesToGameFolderPaths[game];
        // Older Shogun 2 configs used the game directory as a placeholder for Workshop content.
        if (game === "shogun2" && folderPaths.gamePath && folderPaths.contentFolder === folderPaths.gamePath) {
          folderPaths.contentFolder = nodePath.resolve(
            folderPaths.gamePath,
            "..",
            "..",
            "workshop",
            "content",
            gameToSteamId[game],
          );
        }
        folderPaths.customModFolders = folderPaths.customModFolders || [];
        folderPaths.modSourceOrder = normalizeModSourceOrder(
          folderPaths,
          appState.isFeaturesForModdersEnabled || false,
        );
      }
      const currentGameFolderPaths = appData.gamesToGameFolderPaths[appState.currentGame];
      if (currentGameFolderPaths.contentFolder && !fs.existsSync(currentGameFolderPaths.contentFolder)) {
        currentGameFolderPaths.contentFolder = "";
      }
      if (currentGameFolderPaths.gamePath && !fs.existsSync(currentGameFolderPaths.gamePath)) {
        currentGameFolderPaths.gamePath = "";
      }

      appData.currentGame = appState.currentGame;
      initializeAllSchemaForGame(appData.currentGame);
      appData.gameToConfig = appState.games;
      appData.recentPackPaths = sanitizeRecentPackPaths(appState.recentPackPaths, [
        ...vanillaPackNames,
        ...appData.allVanillaPackNames,
      ]);
      appData.isChangingGameProcessPriority = appState.isChangingGameProcessPriority;
      appData.isAppControlEnabled = appState.isAppControlEnabled ?? true;
      appData.isFeaturesForModdersEnabled = appState.isFeaturesForModdersEnabled || false;
      appData.moddersPrefix = appState.moddersPrefix || "";
      appData.isRigidModelV2CompressionEnabled =
        appState.isRigidModelV2CompressionEnabled ?? appData.isRigidModelV2CompressionEnabled;
      appData.compressModsOnUpload = appState.compressModsOnUpload ?? appData.compressModsOnUpload;
      appData.isShowingSkillNodeSetNames = appState.isShowingSkillNodeSetNames ?? appData.isShowingSkillNodeSetNames;
      appData.isShowingSkillsRankPanel = appState.isShowingSkillsRankPanel ?? appData.isShowingSkillsRankPanel;
      appData.isShowingSkillDbKeys = appState.isShowingSkillDbKeys ?? appData.isShowingSkillDbKeys;
      appData.hideRepeatedKeyPrefixes = appState.hideRepeatedKeyPrefixes ?? appData.hideRepeatedKeyPrefixes;
      appData.isGroupingSkillSetsByCulture =
        appState.isGroupingSkillSetsByCulture ?? appData.isGroupingSkillSetsByCulture;
      appData.isShowingHiddenSkills = appState.isShowingHiddenSkills ?? appData.isShowingHiddenSkills;
      appData.isShowingHiddenModifiersInsideSkills =
        appState.isShowingHiddenModifiersInsideSkills ?? appData.isShowingHiddenModifiersInsideSkills;
      appData.isCheckingSkillRequirements = appState.isCheckingSkillRequirements ?? appData.isCheckingSkillRequirements;
      appData.skillTreesDisplayMode = appState.skillTreesDisplayMode ?? appData.skillTreesDisplayMode;
      appData.technologyTreesDisplayMode = appState.technologyTreesDisplayMode ?? appData.technologyTreesDisplayMode;

      await checkWorkshopStagingCleanupOnStartup({
        currentGame: appState.currentGame,
        cleanUpWorkshopModStagingAfterGameExit: appState.cleanUpWorkshopModStagingAfterGameExit,
        appFolderPaths: currentGameFolderPaths,
      });

      // flatten to the single-game view the renderer works with
      const { games, gameFolderPaths, ...options } = appState;
      return {
        ...options,
        ...games[appState.currentGame],
        appFolderPaths: gameFolderPaths[appState.currentGame],
      };
    } finally {
      appData.hasReadConfig = true;
    }
  };
  ipcMain.on("getAllModData", (event, ids: string[]) => {
    // if we keep restarting the app in dev steam refuse requests eventually
    if (isDev) return;
    const workshopIds = ids.filter((id) => id !== "");
    if (workshopIds.length === 0) return;
    fetchModData(
      workshopIds,
      (modData) => {
        tempModDatas.push(modData);
        sendModData();
      },
      (msg) => {
        mainWindow?.webContents.send("handleLog", msg);
        console.log(msg);
      },
    );
  });
  // Cache management for getCustomizableMods
  // This cache stores which tables each pack contains to avoid expensive file scanning
  // Cache entries are invalidated when pack size or lastChangedLocal changes
  interface CustomizableModsCacheEntry {
    size: number;
    lastChangedLocal: number;
    customizableTables: string[]; // Tables found in this pack (e.g., ["db\\abilities\\", "whmmflows\\"])
  }
  type CustomizableModsCache = Record<string, CustomizableModsCacheEntry>; // packPath -> cache entry
  const CACHE_FILE_NAME = "customizable-mods-cache.json";
  // In-memory cache - loaded once and kept in memory
  let customizableModsCache: CustomizableModsCache | null = null;
  let nativeCustomizableRequestId = 0;
  /**
   * Loads the customizable mods cache from disk into memory (only called once)
   * @returns Cache object, or empty object if cache doesn't exist or is invalid
   */
  const loadCustomizableModsCache = async (): Promise<CustomizableModsCache> => {
    if (customizableModsCache !== null) {
      return customizableModsCache;
    }
    try {
      const cacheFilePath = nodePath.join(app.getPath("userData"), CACHE_FILE_NAME);
      const data = await fs.promises.readFile(cacheFilePath, "utf8");
      customizableModsCache = JSON.parse(data);
      return customizableModsCache!;
    } catch (err) {
      // Cache file doesn't exist or is invalid, return empty cache
      customizableModsCache = {};
      return customizableModsCache;
    }
  };
  /**
   * Saves the customizable mods cache to disk
   * @param cache Cache object to save
   */
  const saveCustomizableModsCache = async (cache: CustomizableModsCache): Promise<void> => {
    try {
      const cacheFilePath = nodePath.join(app.getPath("userData"), CACHE_FILE_NAME);
      await fs.promises.writeFile(cacheFilePath, JSON.stringify(cache, null, 2), "utf8");
    } catch (err) {
      console.error("Failed to save customizable mods cache:", err);
    }
  };
  // Cache for cheap pack index metadata keyed by pack path.
  // Entries are invalidated when the file's size or mtime changes
  interface PackHeaderCacheEntry {
    size: number;
    lastChangedLocal: number;
    isMovie: boolean;
    hasStartpos: boolean;
    dependencyPacks: string[];
    /** Absent on entries written before load order rules existed, which forces a re-read. */
    hasLoadOrderRules?: boolean;
    /** Absent on entries written before native patch detection, which forces a re-read. */
    hasNativePatches?: boolean;
    /** Absent on entries written before flow detection, which forces a re-read. */
    hasFlows?: boolean;
    loadOrderRulesFileName?: string;
    /** The parsed rules, kept here so a restart does not reopen every pack that has them. */
    loadOrderRules?: LoadOrderRule[];
  }
  type PackHeaderCache = Record<string, PackHeaderCacheEntry>;
  const PACK_HEADER_CACHE_FILE = "pack-headers-cache.bin";
  let packHeaderCache: PackHeaderCache | null = null;
  const loadPackHeaderCache = createSharedAsyncLoader<PackHeaderCache>(
    async () => {
      const cacheFilePath = nodePath.join(app.getPath("userData"), PACK_HEADER_CACHE_FILE);
      const compressed = await fs.promises.readFile(cacheFilePath);
      const json = await zstdDecompress(compressed);
      const loadedCache = JSON.parse(json.toString("utf8")) as PackHeaderCache;
      packHeaderCache = loadedCache;
      return loadedCache;
    },
    () => {
      const emptyCache: PackHeaderCache = {};
      packHeaderCache = emptyCache;
      return emptyCache;
    },
  );
  const savePackHeaderCache = async (): Promise<void> => {
    if (packMetadataNative.commands()) return;
    if (!packHeaderCache) return;
    try {
      const cacheFilePath = nodePath.join(app.getPath("userData"), PACK_HEADER_CACHE_FILE);
      const json = Buffer.from(JSON.stringify(packHeaderCache), "utf8");
      const compressed = await zstdCompress(json, 1);
      await fs.promises.writeFile(cacheFilePath, compressed);
    } catch (err) {
      console.error("Failed to save pack header cache:", err);
    }
  };
  const readPackHeaderCached = async (path: string): Promise<PackHeaderData> => {
    const nativeCommands = packMetadataNative.commands();
    if (nativeCommands) {
      const result = await nativeCommands.packHeadersScan({
        game: appData.currentGame,
        userDataPath: packMetadataNative.userDataPath(),
        paths: [path],
      });
      const header = result.headers.find((item) => item.path === path);
      if (!header) throw new Error(`Native pack header scan returned no entry for ${path}`);
      return toPackHeaderData(header);
    }
    const cache = await loadPackHeaderCache();
    let stat: { size: number; mtimeMs: number } | null = null;
    try {
      stat = await fs.promises.stat(path);
    } catch {
      // file may not exist — readPackHeader will throw properly
    }
    if (stat) {
      const entry = cache[path];
      if (
        entry &&
        entry.size === stat.size &&
        entry.lastChangedLocal === stat.mtimeMs &&
        typeof entry.hasStartpos === "boolean" &&
        typeof entry.hasLoadOrderRules === "boolean" &&
        typeof entry.hasNativePatches === "boolean" &&
        typeof entry.hasFlows === "boolean"
      ) {
        return {
          path,
          isMovie: entry.isMovie,
          hasStartpos: entry.hasStartpos,
          hasLoadOrderRules: entry.hasLoadOrderRules,
          hasNativePatches: entry.hasNativePatches,
          hasFlows: entry.hasFlows,
          loadOrderRulesFileName: entry.loadOrderRulesFileName,
          dependencyPacks: entry.dependencyPacks,
        };
      }
    }
    const data = await readPackHeader(path, supportsCompression[appData.currentGame]);
    if (stat) {
      cache[path] = {
        size: stat.size,
        lastChangedLocal: stat.mtimeMs,
        isMovie: data.isMovie,
        hasStartpos: data.hasStartpos,
        hasLoadOrderRules: data.hasLoadOrderRules ?? false,
        hasNativePatches: data.hasNativePatches ?? false,
        hasFlows: data.hasFlows ?? false,
        loadOrderRulesFileName: data.loadOrderRulesFileName,
        dependencyPacks: data.dependencyPacks,
      };
    }
    return data;
  };

  /**
   * The rules a pack ships inside itself.
   *
   * Only ever called for packs whose header scan already said they have the file, so the great
   * majority of packs are never reopened for this. The parsed result is cached next to the header
   * data under the same size and mtime key.
   */
  const readModLoadOrderRulesCached = async (
    packPath: string,
    packName: string,
    headerData: PackHeaderData,
  ): Promise<LoadOrderRule[]> => {
    if (!headerData.hasLoadOrderRules) return [];

    const cache = await loadPackHeaderCache();
    const entry = cache[packPath];
    if (entry?.loadOrderRules) return entry.loadOrderRules;

    let rules: LoadOrderRule[] = [];
    try {
      const fileName = headerData.loadOrderRulesFileName ?? LOAD_ORDER_RULES_PACKED_FILE_PATH;
      const pack = await readPack(packPath, { filesToRead: [fileName], skipParsingTables: true });
      const packedFile = pack.packedFiles.find((file) => isLoadOrderRulesPackedFilePath(file.name));
      if (packedFile?.buffer) {
        const parsed = parseLoadOrderRulesFile(decodePackedTextBuffer(packedFile.buffer), packName);
        if (parsed.errors.length > 0) {
          console.log(`load order rules in ${packName} have ${parsed.errors.length} bad line(s):`, parsed.errors);
        }
        rules = parsed.rules;
      }
    } catch (error) {
      // A pack we cannot read rules from simply contributes none; it must not break the mod scan.
      console.log("failed to read load order rules from", packPath, error);
    }

    if (entry) entry.loadOrderRules = rules;
    return rules;
  };
  interface FlowExecutionCacheEntry {
    signatureHash: string;
    createdAt: number;
    modsWithFlows: Array<{ path: string; name: string }>;
    /** Each output with its size and mtime; a hit needs every one unchanged. Absent in older entries: a miss. */
    createdFlowPackFiles?: FlowOutputStamp[];
    /** Packs a flow wrote a full replacement for, which are left out of the mod list. */
    replacedPackPaths?: string[];
    /** Terminal native contributions live in memory and must be rebuilt on each launch. */
    hasRuntimeNativePatchContributions?: boolean;
  }
  interface FlowExecutionCache {
    version: number;
    byGame: Partial<Record<SupportedGames, FlowExecutionCacheEntry>>;
  }
  const FLOW_EXECUTION_CACHE_FILE = "flow-execution-cache.bin";
  // 16: older results may come from overwrite packs whose rebuilt tables lost their original header bytes (a table with no
  // guid and version 0 or none was one byte short, shifting every later file in the pack).
  // 15: older results may come from overwrite packs rebuilt from partly read tables (they silently dropped the unread
  // rows); such launches now stop. Flow outputs after a refused partial save are also decided differently.
  // 13: ONNX key reuse now keeps unshared linked keys by default.
  // 12: ONNX inference uses installed schema versions and supports predictor-compatible feature/writeback settings.
  // 11: packed ONNX inference adds model bytes and tensor bindings to launch outputs.
  // 10: native patch schema outputs can provide Custom Rows Input declarations before patch execution.
  // 9: terminal native patch nodes register contributions in memory rather than saved pack files.
  // 8: native patch template selection and contribution generation now affect saved flow outputs.
  // 7: automatic flow execution uses saved pack content only; also invalidate v6 entries that included staged data.
  // 5: replacement outputs retain the source pack name; older cached outputs may use the Save
  // Changes node's configured name instead.
  const FLOW_EXECUTION_CACHE_VERSION = 16;
  let flowExecutionCache: FlowExecutionCache | null = null;
  const loadFlowExecutionCache = async (): Promise<FlowExecutionCache> => {
    if (flowExecutionCache !== null) return flowExecutionCache;
    try {
      const cacheFilePath = nodePath.join(app.getPath("userData"), FLOW_EXECUTION_CACHE_FILE);
      const compressed = await fs.promises.readFile(cacheFilePath);
      const json = await zstdDecompress(compressed);
      const parsed = JSON.parse(json.toString("utf8")) as FlowExecutionCache;
      if (isCurrentFlowExecutionCache(parsed, FLOW_EXECUTION_CACHE_VERSION)) {
        flowExecutionCache = parsed;
      } else {
        flowExecutionCache = { version: FLOW_EXECUTION_CACHE_VERSION, byGame: {} };
      }
      return flowExecutionCache;
    } catch {
      flowExecutionCache = { version: FLOW_EXECUTION_CACHE_VERSION, byGame: {} };
      return flowExecutionCache;
    }
  };
  const saveFlowExecutionCache = async (): Promise<void> => {
    if (!flowExecutionCache) return;
    try {
      const cacheFilePath = nodePath.join(app.getPath("userData"), FLOW_EXECUTION_CACHE_FILE);
      const json = Buffer.from(JSON.stringify(flowExecutionCache), "utf8");
      const compressed = await zstdCompress(json, 1);
      await fs.promises.writeFile(cacheFilePath, compressed);
    } catch (err) {
      console.error("Failed to save flow execution cache:", err);
    }
  };
  const sortKeysDeep = (value: unknown): unknown => {
    if (Array.isArray(value)) return value.map((entry) => sortKeysDeep(entry));
    if (value && typeof value === "object") {
      const sortedEntries = Object.entries(value as Record<string, unknown>).sort(([first], [second]) =>
        first.localeCompare(second),
      );
      const sortedObject: Record<string, unknown> = {};
      for (const [key, entryValue] of sortedEntries) {
        sortedObject[key] = sortKeysDeep(entryValue);
      }
      return sortedObject;
    }
    return value;
  };
  const getModStatForFlowSignature = async (mod: Mod): Promise<{ size: number; mtimeMs: number } | null> => {
    try {
      const stat = await fs.promises.stat(mod.path);
      return { size: stat.size, mtimeMs: stat.mtimeMs };
    } catch (error) {
      console.error(`Failed to stat enabled mod for flow signature: ${mod.path}`, error);
      return null;
    }
  };
  const getPackSignatureCached = async (packPath: string): Promise<{ size: number; mtimeMs: number } | null> => {
    const headerCache = await loadPackHeaderCache();
    const cachedEntry = headerCache[packPath];
    if (cachedEntry) return { size: cachedEntry.size, mtimeMs: cachedEntry.lastChangedLocal };
    try {
      const stat = await fs.promises.stat(packPath);
      return { size: stat.size, mtimeMs: stat.mtimeMs };
    } catch (error) {
      console.error(`Failed to stat pack for signature: ${packPath}`, error);
      return null;
    }
  };
  const getCompatVanillaPackPaths = (dataFolder: string): string[] => {
    return [...appData.allVanillaPackNames]
      .filter(
        (packName) =>
          packName.startsWith("local_en") || (!packName.startsWith("audio_") && !packName.startsWith("local_")),
      )
      .map((packName) => nodePath.join(dataFolder, packName))
      .toSorted((first, second) => first.localeCompare(second));
  };
  // 3: the Rust engine, whose result depends on the order of the mods.
  const COMPAT_CHECK_CACHE_VERSION = 3;
  interface CompatCheckCacheEntry {
    signatureHash: string;
    createdAt: number;
    packCollisions: PackCollisions;
  }
  let compatCheckCache: CompatCheckCacheEntry | null = null;
  const buildCompatCheckSignature = async (mods: Mod[], vanillaPackPaths: string[]): Promise<string | null> => {
    const nativeCommands = packMetadataNative.commands();
    const modsByPath = [...mods].toSorted((first, second) => first.path.localeCompare(second.path));
    const allPaths = [...new Set([...modsByPath.map((mod) => mod.path), ...vanillaPackPaths])];
    const nativeStats = nativeCommands ? await nativeCommands.packSignatureStat({ paths: allPaths }) : undefined;
    const statsByPath = nativeStats ? new Map(nativeStats.map((item) => [item.path, item])) : undefined;
    const statFor = async (path: string) => {
      if (statsByPath) {
        const stat = statsByPath.get(path);
        return stat?.size != null && stat.lastChangedLocal != null
          ? { size: stat.size, mtimeMs: stat.lastChangedLocal }
          : null;
      }
      try {
        const stat = await fs.promises.stat(path);
        return { size: stat.size, mtimeMs: stat.mtimeMs };
      } catch {
        return null;
      }
    };
    const modSignatureData: Array<{
      path: string;
      name: string;
      loadOrder: number | null;
      size: number;
      mtimeMs: number;
    }> = [];
    for (const mod of modsByPath) {
      const packSig = nativeCommands ? await statFor(mod.path) : await getPackSignatureCached(mod.path);
      if (!packSig) return null;
      modSignatureData.push({
        path: mod.path,
        name: mod.name,
        loadOrder: mod.loadOrder ?? null,
        size: packSig.size,
        mtimeMs: packSig.mtimeMs,
      });
    }
    const vanillaSignatureData: Array<{ path: string; size: number; mtimeMs: number }> = [];
    for (const vanillaPackPath of vanillaPackPaths) {
      const packSig = nativeCommands ? await statFor(vanillaPackPath) : await getPackSignatureCached(vanillaPackPath);
      if (!packSig) continue;
      vanillaSignatureData.push({
        path: vanillaPackPath,
        size: packSig.size,
        mtimeMs: packSig.mtimeMs,
      });
    }
    return hash({
      cacheVersion: COMPAT_CHECK_CACHE_VERSION,
      game: appData.currentGame,
      modOrder: mods.map((mod) => mod.path),
      isCompatCheckingVanillaPacks: appData.isCompatCheckingVanillaPacks,
      mods: modSignatureData,
      vanillaPacks: vanillaSignatureData,
    });
  };
  const buildFlowExecutionSignature = async (
    sortedEnabledMods: Mod[],
    startGameOptions: StartGameOptions,
    dataFolderPath: string,
  ): Promise<string | null> => {
    const enabledModsSignatureData: Array<{
      path: string;
      name: string;
      loadOrder: number | null;
      size: number;
      mtimeMs: number;
    }> = [];
    const modStats = await Promise.all(sortedEnabledMods.map((mod) => getModStatForFlowSignature(mod)));
    for (const [index, mod] of sortedEnabledMods.entries()) {
      const stat = modStats[index];
      if (!stat) return null;
      enabledModsSignatureData.push({
        path: mod.path,
        name: mod.name,
        loadOrder: mod.loadOrder ?? null,
        size: stat.size,
        mtimeMs: stat.mtimeMs,
      });
    }
    enabledModsSignatureData.sort((first, second) => first.path.localeCompare(second.path));
    const vanillaPacksSignatureData: Array<{ path: string; size: number; mtimeMs: number }> = [];
    for (const vanillaPackData of gameToVanillaPacksData[appData.currentGame]) {
      const vanillaPackPath = nodePath.join(dataFolderPath, vanillaPackData.name);
      try {
        const stat = await fs.promises.stat(vanillaPackPath);
        vanillaPacksSignatureData.push({ path: vanillaPackPath, size: stat.size, mtimeMs: stat.mtimeMs });
      } catch (error) {
        console.error(`Failed to stat vanilla pack for flow signature: ${vanillaPackPath}`, error);
        return null;
      }
    }
    vanillaPacksSignatureData.sort((first, second) => first.path.localeCompare(second.path));
    const signaturePayload = {
      cacheVersion: FLOW_EXECUTION_CACHE_VERSION,
      game: appData.currentGame,
      gamePath: appData.gamesToGameFolderPaths[appData.currentGame].gamePath || "",
      enabledMods: enabledModsSignatureData,
      vanillaPacks: vanillaPacksSignatureData,
      userFlowOptions: sortKeysDeep(startGameOptions.userFlowOptions ?? {}),
      packDataOverwrites: sortKeysDeep(startGameOptions.packDataOverwrites ?? {}),
    };
    return hash(signaturePayload);
  };
  ipcMain.on(
    "getCustomizableMods",
    async (event, modPaths: string[], tables: string[], customizableModsHash: string) => {
      const nativeCommands = packMetadataNative.commands();
      if (nativeCommands) {
        if (modPaths.length === 0) return;
        const requestId = ++nativeCustomizableRequestId;
        const game = appData.currentGame;
        const sortedPaths = [...modPaths].sort((firstPath, secondPath) => firstPath.localeCompare(secondPath));
        try {
          const matches = await nativeCommands.customizableModsScan({
            game,
            userDataPath: packMetadataNative.userDataPath(),
            tables,
            packs: sortedPaths.map((path) => ({ path })),
          });
          if (requestId !== nativeCustomizableRequestId || appData.currentGame !== game) return;
          for (const path of sortedPaths) delete appData.customizableMods[path];
          for (const match of matches) appData.customizableMods[match.path] = match.tables;
          appData.lastGetCustomizableMods = sortedPaths;
          if (hash(appData.customizableMods) !== customizableModsHash)
            mainWindow?.webContents.send("setCustomizableMods", appData.customizableMods);
        } catch (error) {
          console.error("Native customizable mods scan failed:", error);
        }
        return;
      }
      // Load cache
      const cache = await loadCustomizableModsCache();
      const customizableMods = {} as Record<string, string[]>;
      for (const modPath of modPaths) {
        if (!appData.packMetaData[modPath]) {
          const stats = await fsExtra.stat(modPath);
          appData.packMetaData[modPath] = { size: stats.size, lastChangedLocal: stats.mtimeMs };
        }
      }
      if (modPaths.length == 0) return;
      // console.log("getCustomizableMods:", modPaths);
      modPaths.sort((firstPath, secondPath) => firstPath.localeCompare(secondPath));
      const newPaths = [] as string[];
      if (appData.lastGetCustomizableMods) {
        for (let i = 0, j = 0; i < modPaths.length + appData.lastGetCustomizableMods.length;) {
          if (i == modPaths.length) {
            break;
          }
          if (j == appData.lastGetCustomizableMods.length) {
            newPaths.push(...modPaths.slice(i));
            break;
          }
          const firstMod = modPaths[i];
          const secondMod = appData.lastGetCustomizableMods[j];
          const comparison = firstMod.localeCompare(secondMod);
          // console.log("comparing", firstMod, secondMod, comparison);
          if (comparison == 0) {
            i++;
            j++;
          } else if (comparison < 1) {
            newPaths.push(firstMod);
            i++;
          } else {
            j++;
          }
        }
        // console.log("old getCustomizableMods paths:", modPaths);
        // console.log("new getCustomizableMods paths:", newPaths);
        if (newPaths.length == 0) {
          appData.lastGetCustomizableMods = modPaths;
          return;
        }
      } else {
        newPaths.push(...modPaths);
      }
      const pathToPack = {} as Record<string, Pack>;
      const modPathsFromCache = [] as string[];
      const modPathsRead = [] as string[];
      for (const modPath of modPaths) {
        const cacheEntry = cache[modPath];
        const packMetaData = appData.packMetaData[modPath];
        // console.log(
        //   "COMPARING:",
        //   cacheEntry,
        //   packMetaData,
        //   cacheEntry.size === packMetaData.size &&
        //     cacheEntry.lastChangedLocal === packMetaData.lastChangedLocal
        // );
        if (
          cacheEntry &&
          packMetaData &&
          cacheEntry.size === packMetaData.size &&
          cacheEntry.lastChangedLocal === packMetaData.lastChangedLocal
        ) {
          customizableMods[modPath] = cacheEntry.customizableTables;
          modPathsFromCache.push(modPath);
          continue;
        }
        const pack = appData.packsData.find((pack) => pack.path == modPath);
        if (pack) {
          pathToPack[modPath] = pack;
        } else {
          modPathsRead.push(modPath);
          const pack = await readModsByPath([modPath], { skipParsingTables: true });
          if (pack[0]) pathToPack[modPath] = pack[0];
        }
      }
      console.log("getCustomizableMods modPathsFromCache:", modPathsFromCache);
      console.log("getCustomizableMods modPathsRead:", modPathsRead);
      const newPacks = Object.entries(pathToPack)
        .filter(([path]) => {
          return newPaths.includes(path);
        })
        .map(([, pack]) => pack);
      // const packs = appData.packsData.filter((pack) => newPaths.includes(pack.path));
      // if (newPacks.length != newPaths.length) {
      //   console.log("Some of the mods not yet read for getCustomizableMods.");
      //   console.log("newPacks:", newPacks);
      //   console.log("newPaths:", newPaths);
      //   return;
      // }
      const pathsWithPackedFiles = [];
      for (const path of modPaths) {
        const pack = pathToPack[path];
        if (pack && pack.packedFiles.length > 0) pathsWithPackedFiles.push(path);
      }
      appData.lastGetCustomizableMods = pathsWithPackedFiles;
      const tablesForMatching = tables.map((table) => `db\\${table}\\`);
      tablesForMatching.push("whmmflows\\");
      let cacheModified = false;
      for (const currentPack of newPacks) {
        const cacheEntry = cache[currentPack.path];
        let foundTables: string[] | undefined;
        // Check if cache is valid for this pack
        if (
          cacheEntry &&
          cacheEntry.size === currentPack.size &&
          cacheEntry.lastChangedLocal === currentPack.lastChangedLocal
        ) {
          // Use cached result
          foundTables = cacheEntry.customizableTables;
        } else {
          // Calculate and update cache
          foundTables = tablesForMatching.filter((tableForMatching) =>
            currentPack.packedFiles.some((packedFile) =>
              tableForMatching === "whmmflows\\"
                ? isPackedFlowName(packedFile.name)
                : packedFile.name.startsWith(tableForMatching),
            ),
          );
          cache[currentPack.path] = {
            size: currentPack.size,
            lastChangedLocal: currentPack.lastChangedLocal,
            customizableTables: foundTables,
          };
          cacheModified = true;
        }
        if (foundTables.length > 0) {
          customizableMods[currentPack.path] = foundTables;
        }
      }
      // Save cache if modified
      if (cacheModified) {
        await saveCustomizableModsCache(cache);
      }
      for (const [packPath, tables] of Object.entries(customizableMods)) {
        appData.customizableMods[packPath] = tables;
      }
      if (hash(appData.customizableMods) == customizableModsHash) {
        console.log("customizableModsHash is the same as customizableMods, don't send it");
      } else {
        mainWindow?.webContents.send("setCustomizableMods", appData.customizableMods);
      }
    },
  );
  ipcMain.on("getPacksInSave", async (event, saveName: string) => {
    mainWindow?.webContents.send("packsInSave", await getPacksInSave(saveName));
  });
  ipcMain.on("requestSaves", async () => {
    mainWindow?.webContents.send("savesPopulated", await getSaveFiles());
  });
  ipcMain.handle("getListOfPacksInSave", async (event, saveName: string) => {
    return getPacksInSave(saveName);
  });
  ipcMain.handle("getPackFilesList", async (event, packPath: string) => {
    try {
      if (packPath.startsWith("memory://"))
        return appData.packsData.find((pack) => pack.path === packPath)?.packedFiles.map((file) => file.name) ?? [];
      return await createMainCommands().packFilesList({ path: packPath, game: appData.currentGame });
    } catch (error) {
      console.error("Failed to get pack files list:", error);
      throw error;
    }
  });
  ipcMain.handle(
    "getPackRowsForSave",
    async (event, packPath: string, tableNames: string[], includeLocs: boolean): Promise<PackRowsForSave> => {
      try {
        return await createMainCommands().packRowsForSave({
          path: packPath,
          game: appData.currentGame,
          schemaPath: getSchemaFilePath(appData.currentGame),
          tables: tableNames,
          includeLocs,
        });
      } catch (error) {
        console.error("Failed to get pack rows for save:", error);
        throw error;
      }
    },
  );
  ipcMain.handle(
    "renamePackedFiles",
    async (
      event,
      packPath: string,
      searchRegex: string,
      replaceText: string,
      useRegex: boolean,
      isDev?: boolean,
      pathFilter?: string,
    ) => {
      try {
        const { renamePackedFilesWithOptions } = await import("./packFileSerializer");
        await renamePackedFilesWithOptions(packPath, searchRegex, replaceText, useRegex, isDev, pathFilter);
      } catch (error) {
        console.error("Failed to rename packed files:", error);
        throw error;
      }
    },
  );
  ipcMain.handle(
    "deletePackedFiles",
    async (
      _event,
      packPath: string,
      filePaths: string[],
    ): Promise<{ success: boolean; removedPaths?: string[]; error?: string }> => {
      try {
        if (!packPath || !Array.isArray(filePaths)) {
          return { success: false, error: "A pack and file path list are required" };
        }

        const names = [...new Set(filePaths.map(normalizePackFilePath).filter(Boolean))];
        const requestedKeys = new Set(names.map(normalizePackFilePathKey));
        let existingNames: string[] = [];
        try {
          existingNames = packPath.startsWith("memory://")
            ? (findPackByPath(packPath)?.packedFiles ?? []).map((file) => file.name)
            : await createMainCommands().packFilesList({ path: packPath, game: appData.currentGame });
        } catch {
          existingNames = (findPackByPath(packPath)?.packedFiles ?? []).map((file) => file.name);
        }
        const knownByKey = new Map<string, string>();
        for (const file of appData.unsavedPacksData[packPath] ?? [])
          knownByKey.set(normalizePackFilePathKey(file.name), file.name);
        for (const name of existingNames) knownByKey.set(normalizePackFilePathKey(name), name);
        const removedPaths = [...requestedKeys]
          .map((key) => knownByKey.get(key))
          .filter((name): name is string => name != undefined);
        await stagePackOperations(
          packPath,
          names.map((name) => ({ kind: "delete", name })),
        );
        return { success: true, removedPaths };
      } catch (error) {
        console.error("Error deleting packed files:", error);
        return {
          success: false,
          error: error instanceof Error ? error.message : "Failed to delete packed files",
        };
      }
    },
  );
  ipcMain.handle(
    "renamePackedFilesInPack",
    async (
      _event,
      packPath: string,
      entries: PackFileRenameEntry[],
    ): Promise<{ success: boolean; removedPaths?: string[]; error?: string }> => {
      try {
        if (!packPath || !Array.isArray(entries) || entries.length === 0) {
          return { success: false, error: "A pack and at least one rename entry are required" };
        }

        const existingUnsavedFiles = appData.unsavedPacksData[packPath] ?? [];
        const existingFileNames = packPath.startsWith("memory://")
          ? (findPackByPath(packPath)?.packedFiles ?? []).map((file) => file.name)
          : await createMainCommands().packFilesList({ path: packPath, game: appData.currentGame });
        const deletedKeys = new Set((appData.deletedPackFilePaths[packPath] ?? []).map(normalizePackFilePathKey));
        const packFilesByKey = new Map(
          existingFileNames
            .filter((name) => !deletedKeys.has(normalizePackFilePathKey(name)))
            .map((name) => [normalizePackFilePathKey(name), { name } as PackedFile] as const),
        );
        const unsavedFilesByKey = new Map(
          existingUnsavedFiles.map((packedFile) => [normalizePackFilePathKey(packedFile.name), packedFile] as const),
        );
        const sourceKeys = new Set<string>();
        const destinationKeys = new Set<string>();
        for (const entry of entries) {
          const originalPath = normalizePackFilePath(entry.originalPath);
          const newPath = normalizePackFilePath(entry.newPath);
          const originalKey = normalizePackFilePathKey(originalPath);
          const destinationKey = normalizePackFilePathKey(newPath);
          if (!originalPath || !newPath || hasParentSegment(newPath)) {
            return { success: false, error: `Invalid rename path: ${entry.originalPath} → ${entry.newPath}` };
          }
          if (sourceKeys.has(originalKey)) {
            return { success: false, error: `The source file is listed more than once: ${originalPath}` };
          }
          if (destinationKeys.has(destinationKey)) {
            return { success: false, error: `Multiple files would be written to ${newPath}` };
          }
          if (!unsavedFilesByKey.has(originalKey) && !packFilesByKey.has(originalKey)) {
            return { success: false, error: `Could not find "${originalPath}" in the pack` };
          }
          if (packFilesByKey.has(destinationKey) || unsavedFilesByKey.has(destinationKey)) {
            // A destination occupied by another selected source is allowed: that source is
            // removed in the same operation. All other destinations are protected from overwrite.
            const isAnotherSource = entries.some(
              (candidate) => normalizePackFilePathKey(candidate.originalPath) === destinationKey,
            );
            if (!isAnotherSource) return { success: false, error: `The destination already exists: ${newPath}` };
          }
          sourceKeys.add(originalKey);
          destinationKeys.add(destinationKey);
        }

        const materializedFiles = await Promise.all(
          entries.map((entry) => materializePackedFileForStaging(packPath, entry.originalPath, entry.newPath)),
        );

        const removedPaths: string[] = [];
        const removedPathKeys = new Set<string>();
        const addRemovedPath = (path: string) => {
          const key = normalizePackFilePathKey(path);
          if (!key || removedPathKeys.has(key)) return;
          removedPathKeys.add(key);
          removedPaths.push(path);
        };

        for (const entry of entries) {
          const originalKey = normalizePackFilePathKey(entry.originalPath);
          const indexedSource = packFilesByKey.get(originalKey);
          addRemovedPath(unsavedFilesByKey.get(originalKey)?.name ?? indexedSource?.name ?? entry.originalPath);
        }

        const operations: PackStageOperation[] = [
          ...[...sourceKeys].map((key) => ({
            kind: "delete" as const,
            name: unsavedFilesByKey.get(key)?.name ?? packFilesByKey.get(key)?.name ?? key,
          })),
          ...materializedFiles.map((file) => ({
            kind: "upsertBytes" as const,
            name: file.name,
            bytesBase64: (file.buffer ?? Buffer.alloc(0)).toString("base64"),
          })),
        ];
        await stagePackOperations(packPath, operations, materializedFiles);
        return { success: true, removedPaths };
      } catch (error) {
        console.error("Error renaming packed files in pack:", error);
        return {
          success: false,
          error: error instanceof Error ? error.message : "Failed to rename packed files",
        };
      }
    },
  );
  ipcMain.handle(
    "executeNode",
    async (
      event,
      nodeExecutionRequest: {
        nodeId: string;
        nodeType: string;
        textValue: string;
        inputData: any;
      },
    ): Promise<{ success: boolean; data?: any; error?: string }> => {
      try {
        console.log(`Executing node ${nodeExecutionRequest.nodeId} (${nodeExecutionRequest.nodeType}) in backend`);
        // Import node execution functions
        const { executeNodeAction } = await import("./nodeExecutor");
        const { UNTRUSTED_INPUT } = await import("./nodeGraph/partialFlowTaint");
        // A lone node has no edges to vouch for its input, so sinks refuse it. Spread first so a
        // request from the renderer cannot supply its own provenance.
        const result = await executeNodeAction({ ...nodeExecutionRequest, inputTaint: UNTRUSTED_INPUT });
        return result;
      } catch (error) {
        console.error("Failed to execute node:", error);
        return {
          success: false,
          error: error instanceof Error ? error.message : "Unknown execution error",
        };
      }
    },
  );
  ipcMain.handle(
    "executeNodeGraph",
    async (
      event,
      graphExecutionRequest: {
        nodes: SerializedNode[];
        connections: SerializedConnection[];
        flowExecution?: {
          flowFileName?: string;
          flowSourcePackPath?: string;
          flowSourcePackName?: string;
        };
      },
    ): Promise<{
      success: boolean;
      executionResults: Array<[string, { success: boolean; data?: any; error?: string; warnings?: string[] }]>;
      totalExecuted: number;
      successCount: number;
      failureCount: number;
      skippedNodeIds?: string[];
      error?: string;
    }> => {
      try {
        console.log(
          `Executing node graph with ${graphExecutionRequest.nodes.length} nodes and ${graphExecutionRequest.connections.length} connections`,
        );
        // Debug: Check generaterows nodes in the IPC request
        graphExecutionRequest.nodes.forEach((node) => {
          if (node.type === "generaterows") {
            console.log(`[IPC-RECEIVED] GenerateRows node ${node.id}:`);
            console.log(`  transformationsLength: ${((node.data as any).transformations || []).length}`);
            console.log(`  transformations:`, JSON.stringify((node.data as any).transformations));
            console.log(`  outputTablesLength: ${((node.data as any).outputTables || []).length}`);
            console.log(`  outputTables:`, JSON.stringify((node.data as any).outputTables));
            console.log(`  has DBNameToDBVersions: ${!!(node.data as any).DBNameToDBVersions}`);
          }
        });
        console.log("graphExecutionRequest summary:", {
          nodeCount: graphExecutionRequest.nodes.length,
          connectionCount: graphExecutionRequest.connections.length,
          nodeTypes: graphExecutionRequest.nodes.map((n) => ({ id: n.id, type: n.type })),
        });
        // The Rust engine runs the graph; only with the addon off does the (deprecated) TypeScript executor below.
        // A native error is thrown, never retried on TypeScript.
        const { executeManualGraphNatively } = await import("./utility/flowsNative");
        const nativeResult = await executeManualGraphNatively(graphExecutionRequest);
        if (nativeResult) return nativeResult;
        // Import graph execution function
        const { executeNodeGraph } = await import("./nodeGraphExecutor");
        const executionContext = createFlowExecutionContext();
        executionContext.isManualRun = true;
        executionContext.flowFileName = graphExecutionRequest.flowExecution?.flowFileName;
        executionContext.flowSourcePackPath = graphExecutionRequest.flowExecution?.flowSourcePackPath;
        executionContext.flowSourcePackName = graphExecutionRequest.flowExecution?.flowSourcePackName;
        const result = await executeNodeGraph({
          ...graphExecutionRequest,
          executionContext,
        });
        // Convert Map to Array for serialization
        const serializedExecutionResults = Array.from(result.executionResults.entries());
        return {
          ...result,
          executionResults: serializedExecutionResults,
        };
      } catch (error) {
        console.error("Failed to execute node graph:", error);
        return {
          success: false,
          executionResults: [],
          totalExecuted: 0,
          successCount: 0,
          failureCount: 0,
          error: error instanceof Error ? error.message : "Unknown graph execution error",
        };
      }
    },
  );
  ipcMain.handle("saveNodeFlow", async (event, flowName: string, flowData: string, packPath: string) => {
    try {
      console.log("saveNodeFlow:", flowName);
      const normalizedFlowName = normalizePackedFlowName(flowName);
      if (!normalizedFlowName) {
        return { success: false, error: "Enter a valid flow name" };
      }

      const oldSnapshot = findPackedFileInList(appData.unsavedPacksData[packPath] ?? [], normalizedFlowName);
      const storedFlowName = oldSnapshot?.name ?? normalizedFlowName;
      const buffer = Buffer.from(flowData);
      const newFile = { name: storedFlowName, file_size: buffer.length, start_pos: -1, text: flowData } as PackedFile;
      await stagePackOperations(packPath, [{ kind: "upsertText", name: storedFlowName, text: flowData }], [newFile]);
      return { success: true, filePath: storedFlowName };
    } catch (error) {
      console.error("Error saving node flow:", error);
      return {
        success: false,
        error: error instanceof Error ? error.message : "Failed to save flow",
      };
    }
  });
  ipcMain.handle("saveDBTableEdits", async (event, packPath: string, packedFile: PackedFile) => {
    try {
      if (packedFile.readOnly || packedFile.parseError) {
        return { success: false, error: `Cannot save unreadable DB table "${packedFile.name}"` };
      }
      if (!packedFile.schemaFields || !packedFile.tableSchema) {
        return {
          success: false,
          error: `Cannot save DB table "${packedFile.name}" without schema fields and table schema`,
        };
      }

      const buffer = serializePackFileDataToBuffer({
        name: packedFile.name,
        schemaFields: packedFile.schemaFields,
        tableSchema: packedFile.tableSchema,
        version: packedFile.version,
      });

      const nextUnsavedFile = {
        ...packedFile,
        buffer,
        file_size: buffer.length,
      } as PackedFile;
      await stagePackOperations(
        packPath,
        [
          {
            kind: isLocPackedFilePath(packedFile.name) ? "upsertLoc" : "upsertDb",
            name: packedFile.name,
            schemaFields: packedFile.schemaFields,
            tableSchema: packedFile.tableSchema,
            ...(!isLocPackedFilePath(packedFile.name)
              ? { version: packedFile.version ?? null, dbPreamble: Array.from(packedFile.dbPreamble ?? []) }
              : {}),
          } as unknown as PackStageOperation,
        ],
        [nextUnsavedFile],
      );

      return { success: true };
    } catch (error) {
      console.error("Error saving DB table edits:", error);
      return {
        success: false,
        error: error instanceof Error ? error.message : "Failed to save DB table edits",
      };
    }
  });
  ipcMain.handle("saveTextPackedFileEdits", async (event, packPath: string, filePath: string, text: string) => {
    try {
      const buffer = Buffer.from(text, "utf8");
      const snapshot = { name: filePath, file_size: buffer.length, start_pos: -1, text } as PackedFile;
      await stagePackOperations(packPath, [{ kind: "upsertText", name: filePath, text }], [snapshot]);

      return { success: true };
    } catch (error) {
      console.error("Error saving text packed file edits:", error);
      return {
        success: false,
        error: error instanceof Error ? error.message : "Failed to save text packed file edits",
      };
    }
  });
  /**
   * Drops everything read from a pack file that has just been written over or changed externally,
   * so the next read sees the new contents instead of the old ones.
   */
  const invalidateCachedPackData = async (packPath: string) => {
    try {
      await createMainCommands().packInvalidate({ path: packPath });
    } catch (error) {
      // Older non-viewer writers can still run without the addon; keep their established cache
      // cleanup even when there is no Rust registry entry to invalidate.
      console.warn("Could not invalidate Rust pack reader:", packPath, error);
    }
    appData.packsData = appData.packsData.filter((packData) => packData.path !== packPath);
    const hadCustomizableMod = packPath in appData.customizableMods;
    invalidateCustomizableModPath(appData, packPath);
    if (hadCustomizableMod) {
      mainWindow?.webContents.send("setCustomizableMods", appData.customizableMods);
    }
    const nativeMetadataCommands = packMetadataNative.commands();
    if (nativeMetadataCommands) {
      const userDataPath = packMetadataNative.userDataPath();
      const outcomes = await Promise.allSettled([
        nativeMetadataCommands.packHeadersInvalidate({ userDataPath, paths: [packPath] }),
        nativeMetadataCommands.customizableModsInvalidate({ userDataPath, paths: [packPath] }),
      ]);
      for (const outcome of outcomes) {
        if (outcome.status === "rejected")
          console.warn("Could not invalidate native pack metadata:", packPath, outcome.reason);
      }
    } else {
      const customizableModsCache = await loadCustomizableModsCache();
      if (packPath in customizableModsCache) {
        delete customizableModsCache[packPath];
        await saveCustomizableModsCache(customizableModsCache);
      }
      if (packHeaderCache) {
        delete packHeaderCache[packPath];
        await savePackHeaderCache();
      }
    }
    // The cache is lazy-loaded. Load it before invalidating so a persisted entry cannot survive a
    // save merely because this process has not needed the cache yet.
    const { invalidateLaunchCache } = await import("./utility/flowsNative");
    if (await invalidateLaunchCache(app.getPath("userData"), appData.currentGame)) {
      flowExecutionCache = null;
      return;
    }
    const flowCache = await loadFlowExecutionCache();
    if (flowCache.byGame[appData.currentGame]) {
      delete flowCache.byGame[appData.currentGame];
      await saveFlowExecutionCache();
    }
  };
  const invalidateAfterPackWrite = async (packPath: string) => {
    try {
      await invalidateCachedPackData(packPath);
    } catch (error) {
      console.warn("Pack was written, but cache invalidation was incomplete:", packPath, error);
    }
  };
  ipcMain.handle("savePackWithUnsavedFiles", async (event, packPath: string) => {
    try {
      console.log("savePackWithUnsavedFiles:", packPath);
      // Memory packs must use "Save As" since they don't have a disk location
      if (packPath.startsWith("memory://")) {
        return {
          success: false,
          error: "Memory packs must use 'Save As' to specify a save location",
        };
      }
      const unsavedFiles = appData.unsavedPacksData[packPath] ?? [];
      const deletedPaths = appData.deletedPackFilePaths[packPath] ?? [];
      if (unsavedFiles.length === 0 && deletedPaths.length === 0) {
        return {
          success: false,
          error: "No unsaved files found for this pack",
        };
      }
      let savePath = packPath;
      let replacedOriginal = true;
      try {
        const result = await createMainCommands().packSave({ path: packPath, game: appData.currentGame });
        savePath = result.savedPath;
        replacedOriginal = result.replacedOriginal;
      } catch (error) {
        // If we can't overwrite (file in use/locked), save as _modified instead
        if (error instanceof BackendCommandError && error.code === "PACK_TARGET_LOCKED") {
          console.log("Cannot overwrite pack (file in use), saving as _modified instead");
          const packDir = nodePath.dirname(packPath);
          const packName = nodePath.basename(packPath, ".pack");
          savePath = nodePath.join(packDir, `${packName}_modified.pack`);
          replacedOriginal = false;
          await createMainCommands().packSave({
            path: packPath,
            game: appData.currentGame,
            destination: savePath,
            overwrite: true,
          });
          console.log(`Pack saved to: ${savePath}`);
        } else {
          throw error;
        }
      }
      if (replacedOriginal) await rememberProgrammaticPackWrite(savePath);
      if (replacedOriginal) {
        await invalidateAfterPackWrite(savePath);
        updateSavedPackLoadOrderRules(savePath, unsavedFiles, deletedPaths, nodePath.basename(packPath, ".pack"));
        broadcastSavedPackData(packPath, unsavedFiles, deletedPaths);
      }
      // Clear unsaved files for this pack
      delete appData.unsavedPacksData[packPath];
      delete appData.deletedPackFilePaths[packPath];
      broadcastPackStagingState(packPath);
      return {
        success: true,
        savedPath: savePath,
        replacedOriginal,
        warning: !replacedOriginal
          ? "Could not replace original pack (file in use). Saved as _modified.pack instead."
          : undefined,
      };
    } catch (error) {
      console.error("Error saving pack with unsaved files:", error);
      return {
        success: false,
        error: error instanceof Error ? error.message : "Failed to save pack",
      };
    }
  });
  ipcMain.handle(
    "savePackAsWithUnsavedFiles",
    async (event, packPath: string, newPackName: string, newPackDirectory: string, overwriteExisting?: boolean) => {
      try {
        console.log("savePackAsWithUnsavedFiles:", packPath, newPackName, newPackDirectory);
        // No unsaved files is not an error: Save As on an untouched pack means "save a copy of it".
        const unsavedFiles = appData.unsavedPacksData[packPath] ?? [];
        const deletedPaths = appData.deletedPackFilePaths[packPath] ?? [];
        const isMemoryPack = packPath.startsWith("memory://");
        // Create new pack path with user-provided name and directory
        const savePath = nodePath.join(newPackDirectory, `${newPackName}.pack`);
        const plan = planSaveAs({
          isMemoryPack,
          unsavedFileCount: unsavedFiles.length + deletedPaths.length,
          targetExists: fsExtra.existsSync(savePath),
          targetIsSourcePack: !isMemoryPack && nodePath.resolve(savePath) === nodePath.resolve(packPath),
          overwriteExisting: !!overwriteExisting,
        });

        if (plan.action === "reject") return { success: false, error: plan.reason };
        if (plan.action === "confirmOverwrite") {
          // Its own outcome rather than a plain error, so the caller can offer to overwrite instead
          // of making the user pick another name. Nothing has been written at this point.
          return {
            success: false,
            alreadyExists: true,
            savedPath: savePath,
            error: `Pack file already exists at: ${savePath}`,
          };
        }
        if (plan.action === "leaveAsIs") {
          return {
            success: true,
            savedPath: savePath,
            warning: "There were no unsaved changes, so the pack was left as it is.",
          };
        }
        let saveResult;
        try {
          saveResult = await createMainCommands().packSave({
            path: packPath,
            game: appData.currentGame,
            destination: savePath,
            overwrite: !!overwriteExisting,
          });
        } catch (error) {
          if (error instanceof BackendCommandError && error.code === "PACK_TARGET_EXISTS") {
            return { success: false, alreadyExists: true, savedPath: savePath, error: error.message };
          }
          throw error;
        }
        if (plan.action === "copyPack") {
          // A file copy carries the source's last-modified time over on Windows, so a pack saved
          // just now shows up as however old the pack it came from was. The written path gets a
          // current timestamp for free, and mod load order and update checks read this date, so the
          // copy is stamped to match.
          const savedAt = new Date();
          await fsExtra.utimes(savePath, savedAt, savedAt);
          console.log(`Pack copied to: ${savePath}`);
          if (overwriteExisting) await invalidateAfterPackWrite(savePath);
          return { success: true, savedPath: savePath };
        }

        console.log(`Pack saved to: ${savePath}`);
        // Whatever was read from the pack we just wrote over describes the old file now.
        if (overwriteExisting || saveResult.replacedOriginal) await invalidateAfterPackWrite(savePath);
        updateSavedPackLoadOrderRules(savePath, unsavedFiles, deletedPaths);
        // Clear unsaved files for this pack
        delete appData.unsavedPacksData[packPath];
        delete appData.deletedPackFilePaths[packPath];
        broadcastPackStagingState(packPath);
        return { success: true, savedPath: savePath };
      } catch (error) {
        console.error("Error saving pack as with unsaved files:", error);
        return {
          success: false,
          error: error instanceof Error ? error.message : "Failed to save pack",
        };
      }
    },
  );
  ipcMain.handle("getVisualsUnitsData", async (event, enabledMods: Mod[]) => {
    try {
      const game = appData.currentGame;
      const dataFolder = appData.gamesToGameFolderPaths[game].dataFolder;
      if (!dataFolder) {
        return { success: false, error: "Data folder is not configured for the current game" };
      }
      // Throws the clear "needs the WHMM native addon" error (WHMM_NATIVE=off, a missing addon) before any cache work.
      const backend = getMainBackend();
      const enabledModPaths = enabledMods.map((mod) => mod.path);
      const sortedEnabledMods = sortByNameAndLoadOrder(enabledMods);
      const dbPriorityMods = sortedEnabledMods.toReversed();
      const dbPackName = gameToPackWithDBTablesName[game] || "db.pack";
      const dbPackPath = nodePath.join(dataFolder, dbPackName);
      const dataPackPath = nodePath.join(dataFolder, "data.pack");
      const localPackPaths = getVanillaLocalisationPackPaths(dataFolder);
      const vanillaVariantsPackPaths = [...appData.allVanillaPackNames]
        .filter((packName) => packName.toLowerCase().startsWith("variants"))
        .map((packName) => nodePath.join(dataFolder, packName))
        .filter((packPath) => fsExtra.existsSync(packPath))
        .toSorted((first, second) => collator.compare(nodePath.basename(first), nodePath.basename(second)));
      // Keep this in low->high priority order so later packs override earlier ones in search aggregation.
      const fileSearchPackPaths = [
        ...vanillaVariantsPackPaths,
        ...(fsExtra.existsSync(dataPackPath) ? [dataPackPath] : []),
        ...sortedEnabledMods.map((mod) => mod.path),
      ];
      const userDataPath = app.getPath("userData");
      const { signature: vanillaCacheSignature, signatureInputs: vanillaSignatureInputs } =
        await getVisualsVanillaSignature(game, dbPackPath);

      // The unit list (tables and locs) is built by the Rust `visuals_units` command from the vanilla caches below,
      // which are made current here and passed by path; it keeps its own per-pack contribution cache.
      const vanillaDbCachePath = await getMainVanillaDbCachePath(game);
      const vanillaLocCachePath = await ensureMainVanillaLocCachePath({ game, packPaths: localPackPaths });
      if (!vanillaLocCachePath) {
        return { success: false, error: "The vanilla localisation cache could not be built for the visuals tab" };
      }
      const unitsResultJson = await backend.command(
        "visuals_units",
        JSON.stringify(
          buildVisualsUnitsArgs({
            game,
            schemaPath: getSchemaFilePath(game),
            dbPackPath,
            vanillaDbCachePath,
            vanillaLocCachePath,
            sortedMods: sortedEnabledMods,
            cachePath: nodePath.join(userDataPath, VISUALS_CACHE_DIR, visualsUnitsCacheFileName(game)),
            appVersion: app.getVersion(),
          }),
        ),
        null,
      );

      // The searchable file lists stay in the TypeScript cache (`files`); prefill the session from it when every
      // pack is current.
      const visualsCache =
        (await loadVanillaVisualsCache(userDataPath, vanillaCacheSignature, vanillaSignatureInputs)) ??
        createEmptyVisualsDataCache();
      const visualsModSegments: VisualsModSegments = {
        ...(await loadVisualsModSegments(userDataPath, enabledModPaths)),
      };
      const modPathKeys = new Set(enabledModPaths.map(visualsModSegmentKey));
      const identities = new Map<string, VisualsPackCacheIdentity>();
      await Promise.all(
        Array.from(new Set([...enabledModPaths, ...vanillaVariantsPackPaths, dataPackPath])).map(async (packPath) => {
          const identity = await getVisualsPackIdentity(packPath);
          if (identity) identities.set(packPath, identity);
        }),
      );
      // Refresh the LRU stamp for every enabled segment, including a segment reused without a read.
      const now = Date.now();
      let didChangeModSegments = false;
      for (const packPath of enabledModPaths) {
        const identity = identities.get(packPath);
        const segment = identity ? getCurrentVisualsModSegment(visualsModSegments, identity) : undefined;
        if (segment) {
          segment.lastUsedMs = now;
          didChangeModSegments = true;
        }
      }
      const cachedFileContributions: VisualsFileResult[][] = [];
      let areAllFileContributionsCached = true;
      for (const packPath of fileSearchPackPaths) {
        let identity = identities.get(packPath);
        if (!identity) {
          identity = await getVisualsPackIdentity(packPath);
          if (identity) identities.set(packPath, identity);
        }
        const files = identity
          ? modPathKeys.has(visualsModSegmentKey(packPath))
            ? getCurrentVisualsModSegment(visualsModSegments, identity)?.files
            : getCurrentVisualsPackCacheEntry(visualsCache, identity)?.files
          : undefined;
        if (!files) {
          areAllFileContributionsCached = false;
          break;
        }
        cachedFileContributions.push(files);
      }
      if (didChangeModSegments) {
        await saveVisualsModSegments(userDataPath, visualsModSegments, []);
      }
      const sessionId = `visuals_${hash({
        game,
        language: appData.currentLanguage || "en",
        enabledModPaths: [...enabledModPaths].sort(),
      })}`;
      visualsSessions.set(sessionId, {
        sessionId,
        enabledModPaths,
        vanillaCacheSignature,
        dbPriorityPackPaths: [dbPackPath, ...dbPriorityMods.map((mod) => mod.path)],
        fileSearchPackPaths,
        visualFiles: areAllFileContributionsCached ? mergeVisualsFileContributions(cachedFileContributions) : undefined,
        variantMeshCatalogs: new Map(),
        createdAt: Date.now(),
      });
      // A JSON string: the unit list goes to the renderer without being parsed in this process (the preload wrapper
      // of `getVisualsUnitsData` parses it).
      return buildVisualsUnitsResponse(sessionId, unitsResultJson);
    } catch (error) {
      console.error("Error building visuals units data:", error);
      return {
        success: false,
        error: error instanceof Error ? error.message : "Failed to build visuals units data",
      };
    }
  });
  ipcMain.handle("readVariantMeshDefinition", async (event, sessionId: string, fileName: string) => {
    try {
      const session = visualsSessions.get(sessionId);
      if (!session) return { success: false, error: "Visuals session expired or missing" };
      const resolved = await resolveVisualsFileInSession(session, fileName, {
        variantMeshDefinitionFallback: true,
      });
      if (!resolved?.requestedPath) return { success: false, error: "Missing variantmeshdefinition path" };
      if (!resolved.pack || !resolved.fileName) {
        return {
          success: false,
          error: `File not found in enabled mods or vanilla visuals packs (variants*.pack/data.pack): ${resolved.requestedPath}`,
        };
      }
      await readFromExistingPack(resolved.pack, {
        filesToRead: [resolved.fileName],
        skipParsingTables: true,
      });
      const refreshedFile = findPackedFileCaseInsensitive(resolved.pack, resolved.fileName);
      if (refreshedFile) {
        const text = decodePackedFileText(refreshedFile);
        if (text == null) {
          return { success: false, error: `Unable to decode ${resolved.fileName}` };
        }
        return {
          success: true,
          text,
          resolved: {
            packPath: resolved.packPath,
            fileName: resolved.fileName,
          },
        };
      }
      return { success: false, error: `File was found but could not be reloaded: ${resolved.fileName}` };
    } catch (error) {
      console.error("Error reading variantmeshdefinition:", error);
      return {
        success: false,
        error: error instanceof Error ? error.message : "Failed to read variantmeshdefinition",
      };
    }
  });
  ipcMain.handle("getVisualsVariantMeshCatalog", async (_event, sessionId: string, assetPath: string) => {
    try {
      const session = visualsSessions.get(sessionId);
      if (!session) return { success: false, error: "Visuals session expired or missing" };
      const normalizedPath = normalizePackFilePath(assetPath || "");
      if (!normalizedPath) return { success: false, error: "Missing variantmeshdefinition path" };
      const cacheKey = normalizedPath.toLowerCase();
      const cached = session.variantMeshCatalogs.get(cacheKey);
      const catalogPromise =
        cached ||
        buildVariantMeshCatalog(normalizedPath, async (definitionPath) => {
          const resolved = await resolveVisualsFileInSession(session, definitionPath, {
            variantMeshDefinitionFallback: true,
          });
          if (!resolved?.pack || !resolved.fileName) return undefined;
          await readFromExistingPack(resolved.pack, {
            filesToRead: [resolved.fileName],
            skipParsingTables: true,
          });
          const refreshedFile = findPackedFileCaseInsensitive(resolved.pack, resolved.fileName);
          return refreshedFile ? decodePackedFileText(refreshedFile) : undefined;
        });
      if (!cached) session.variantMeshCatalogs.set(cacheKey, catalogPromise);
      try {
        return { success: true, catalog: await catalogPromise };
      } catch (error) {
        if (session.variantMeshCatalogs.get(cacheKey) === catalogPromise) session.variantMeshCatalogs.delete(cacheKey);
        throw error;
      }
    } catch (error) {
      return {
        success: false,
        error: error instanceof Error ? error.message : "Failed to resolve Visuals appearances",
      };
    }
  });
  ipcMain.handle("searchVisualsFiles", async (event, sessionId: string, query: string, offset = 0, limit = 1000) => {
    try {
      const session = visualsSessions.get(sessionId);
      if (!session) return { success: false, error: "Visuals session expired or missing" };
      const normalizedQuery = normalizePackFilePathKey(query || "");
      const cachedFiles = await getVisualsFilesForSession(session);
      const allResults = normalizedQuery
        ? cachedFiles.filter((file) => normalizePackFilePathKey(file.path).includes(normalizedQuery))
        : cachedFiles;
      const safeOffset = Math.max(0, offset || 0);
      const safeLimit = Math.max(1, Math.min(1000, limit || 1000));
      return {
        success: true,
        total: allResults.length,
        results: allResults.slice(safeOffset, safeOffset + safeLimit),
      };
    } catch (error) {
      console.error("Error searching visuals files:", error);
      return {
        success: false,
        error: error instanceof Error ? error.message : "Failed to search visuals files",
      };
    }
  });
  ipcMain.handle(
    "openInAssetEditor",
    async (
      event,
      sessionId: string,
      packInternalPath: string,
      mode: "new" | "existing",
      preferredPackPath?: string,
    ) => {
      try {
        const session = visualsSessions.get(sessionId);
        if (!session) return { success: false, error: "Visuals session expired or missing" };
        if (mode !== "new" && mode !== "existing") {
          return { success: false, error: `Invalid AssetEditor open mode: ${String(mode)}` };
        }
        if (process.platform !== "win32") {
          return { success: false, error: "AssetEditor IPC is supported only on Windows." };
        }
        const resolved = await resolveVisualsFileInSession(session, packInternalPath, {
          variantMeshDefinitionFallback: true,
          preferredPackPath,
        });
        if (!resolved?.requestedPath) return { success: false, error: "Missing file path" };
        if (!resolved.packPath || !resolved.fileName) {
          return {
            success: false,
            error: `File not found in enabled mods or vanilla visuals packs (variants*.pack/data.pack): ${resolved.requestedPath}`,
          };
        }
        const response = await sendAssetEditorOpenRequest({
          path: resolved.fileName,
          packPathOnDisk: resolved.packPath,
          openInExistingKitbashTab: mode === "existing",
        });
        if (!response.ok) {
          return {
            success: false,
            error: response.error || "AssetEditor rejected the open request",
            resolved: {
              packPath: resolved.packPath,
              fileName: resolved.fileName,
            },
            response,
          };
        }
        return {
          success: true,
          resolved: {
            packPath: resolved.packPath,
            fileName: resolved.fileName,
          },
          response,
        };
      } catch (error) {
        console.error("Error sending AssetEditor open request:", error);
        if ((error as NodeJS.ErrnoException | null)?.code === "ENOENT") {
          // Nothing is listening on the pipe; say whether that is because AssetEditor is closed.
          const isRunning = await isWindowsProcessRunning("AssetEditor.exe");
          return {
            success: false,
            error:
              isRunning === false
                ? "AssetEditor isn't running. Start AssetEditor, then try again."
                : isRunning
                  ? "AssetEditor is running but isn't accepting requests from WHMM. It may still be starting, or it may be a build without WHMM IPC support."
                  : "Couldn't reach AssetEditor. Make sure it is running, then try again.",
          };
        }
        return {
          success: false,
          error: error instanceof Error ? error.message : "Failed to send AssetEditor open request",
        };
      }
    },
  );
  ipcMain.handle(
    "copyPackedFileToPack",
    async (
      _event,
      sourcePackPath: string,
      filePath: string,
      targetPackPath: string,
      overwriteExisting = false,
      destinationFilePath?: string,
    ) => {
      try {
        if (!sourcePackPath || !filePath || !targetPackPath) {
          return { success: false, error: "A source pack, file, and target pack are required" };
        }

        if (packPathKey(sourcePackPath) === packPathKey(targetPackPath)) {
          return { success: false, error: "The destination must be a different pack" };
        }

        const normalizedFilePath = normalizePackFilePath(filePath);
        const normalizedDestinationFilePath = normalizePackFilePath(destinationFilePath || normalizedFilePath);
        const sourceDBTable = parseDBTablePath(normalizedFilePath);
        const destinationDBTable = parseDBTablePath(normalizedDestinationFilePath);
        const targetUnsavedFiles = appData.unsavedPacksData[targetPackPath] || [];
        const targetPack = appData.packsData.find(
          (pack) => pack.path === targetPackPath || packPathKey(pack.path) === packPathKey(targetPackPath),
        );
        const targetDeletedKeys = new Set(
          (appData.deletedPackFilePaths[targetPackPath] ?? []).map(normalizePackFilePathKey),
        );
        const targetFileNames = targetPackPath.startsWith("memory://")
          ? (targetPack?.packedFiles ?? []).map((file) => file.name)
          : await createMainCommands().packFilesList({ path: targetPackPath, game: appData.currentGame });
        const targetNames = new Set([
          ...targetFileNames
            .filter((name) => !targetDeletedKeys.has(normalizePackFilePathKey(name)))
            .map(normalizePackFilePathKey),
          ...targetUnsavedFiles
            .filter((file) => !targetDeletedKeys.has(normalizePackFilePathKey(file.name)))
            .map((file) => normalizePackFilePathKey(file.name)),
        ]);
        const destinationKey = normalizePackFilePathKey(normalizedDestinationFilePath);
        const targetHasDestination = targetNames.has(destinationKey);
        if (
          sourceDBTable &&
          (sourceDBTable.dbFolder === DEFAULT_DB_TABLE_ROOT || sourceDBTable.dbFolder === UNUSED_DB_TABLE_ROOT) &&
          destinationFilePath &&
          !overwriteExisting &&
          [...targetFileNames, ...targetUnsavedFiles.map((file) => file.name)]
            .filter((targetName) => !targetDeletedKeys.has(normalizePackFilePathKey(targetName)))
            .some((targetName) => {
              const targetDBTable = parseDBTablePath(targetName);
              return (
                destinationDBTable && targetDBTable?.dbName.toLowerCase() === destinationDBTable.dbName.toLowerCase()
              );
            })
        ) {
          return {
            success: false,
            targetPackPath,
            filePath: normalizedDestinationFilePath,
            error: `The destination already contains a table named "${destinationDBTable?.dbName}"`,
          };
        }
        if (
          sourceDBTable &&
          (sourceDBTable.dbFolder === DEFAULT_DB_TABLE_ROOT || sourceDBTable.dbFolder === UNUSED_DB_TABLE_ROOT) &&
          !destinationFilePath &&
          !overwriteExisting &&
          [...targetFileNames, ...targetUnsavedFiles.map((file) => file.name)]
            .filter((targetName) => !targetDeletedKeys.has(normalizePackFilePathKey(targetName)))
            .some((targetName) => {
              const targetDBTable = parseDBTablePath(targetName);
              return targetDBTable?.dbName.toLowerCase() === sourceDBTable.dbName.toLowerCase();
            })
        ) {
          return {
            success: false,
            tableNameRequired: true,
            targetPackPath,
            filePath: normalizedFilePath,
            tableName: sourceDBTable.dbName,
          };
        }
        if (targetHasDestination && !overwriteExisting) {
          return {
            success: false,
            overwriteRequired: true,
            targetPackPath,
            filePath: normalizedDestinationFilePath,
          };
        }

        const copiedFile = await materializePackedFileForStaging(
          sourcePackPath,
          normalizedFilePath,
          destinationFilePath || normalizedFilePath,
        );
        const copiedFileName = copiedFile.name;

        const copiedBytes = copiedFile.buffer;
        if (!copiedBytes) throw new Error(`Could not read "${normalizedFilePath}" from the source pack`);
        await stagePackOperations(
          targetPackPath,
          [{ kind: "upsertBytes", name: copiedFileName, bytesBase64: copiedBytes.toString("base64") }],
          [copiedFile],
        );

        return { success: true, targetPackPath, filePath: copiedFileName };
      } catch (error) {
        console.error("Error copying packed file to pack:", error);
        return {
          success: false,
          error: error instanceof Error ? error.message : "Failed to copy packed file",
        };
      }
    },
  );
  ipcMain.handle(
    "inspectOnnxFlowPack",
    async (
      _event,
      request: {
        packPath: string;
        mode: "bundle" | "standalone";
        rootTableName: string;
        modelsDirectory?: string;
        modelsManifestPath?: string;
        preprocessorManifestPath?: string;
        preprocessorModelPath?: string;
        standaloneModelPath?: string;
      },
    ) => {
      try {
        const packPath = request.packPath;
        if (!packPath) throw new Error("Choose an ONNX source pack");
        const { inspectOnnxPackNatively } = await import("./utility/flowsNative");
        const nativeInspection = await inspectOnnxPackNatively(request);
        if (nativeInspection !== undefined) return nativeInspection;
        const rootTableName = request.rootTableName || "main_units_tables";
        const schema = selectOnnxSchemaVersions(
          await getSchemaForGame(appData.currentGame),
          await getDefaultTableVersionsForGame(appData.currentGame),
        );
        const index = await readPack(packPath, { skipParsingTables: true, skipSorting: true });
        const entryByPath = new Map(
          index.packedFiles.map((entry) => [normalizePackFilePathKey(entry.name), entry.name]),
        );
        const readEntries = async (paths: string[]) => {
          const normalizedPaths = paths.map((filePath) => {
            const safePath = filePath.replace(/\\/g, "/");
            if (!isSafeOnnxPackPath(safePath)) throw new Error(`Unsafe ONNX packed-file path: ${filePath}`);
            const packedName = entryByPath.get(normalizePackFilePathKey(safePath.replace(/\//g, "\\")));
            if (!packedName) throw new Error(`Source pack is missing '${filePath}'`);
            return packedName;
          });
          const result = await readPack(packPath, {
            skipParsingTables: true,
            skipSorting: true,
            filesToRead: normalizedPaths,
          });
          return new Map(result.packedFiles.map((entry) => [normalizePackFilePathKey(entry.name), entry]));
        };
        const readBytes = (entry: PackedFile | undefined, label: string): Buffer => {
          if (entry?.buffer) return entry.buffer;
          if (entry?.text !== undefined) return Buffer.from(entry.text, "utf8");
          throw new Error(`Packed file '${label}' has no readable payload`);
        };
        const bindingInfo = (name: string, type: "float32" | "string") => {
          const inferred = inferOnnxInputBinding({ name, type }, rootTableName, schema);
          return { defaultBinding: inferred.defaultBinding, options: inferred.options };
        };
        const bindingCandidates = {
          columns: getOnnxColumnBindingOptions(rootTableName, schema, "any"),
          references: inferOnnxInputBinding({ name: "is_ranged", type: "float32" }, rootTableName, schema).options,
        };
        if (request.mode === "standalone") {
          const modelPath = request.standaloneModelPath || "";
          if (!isSafeOnnxPackPath(modelPath))
            throw new Error("Standalone model path must be a safe relative packed-file path");
          const entries = await readEntries([modelPath]);
          const modelBytes = readBytes(
            entries.get(normalizePackFilePathKey(modelPath.replace(/\//g, "\\"))),
            modelPath,
          );
          const metadata = await inspectStandaloneOnnxBytes(modelBytes);
          let target: { tableName: string; column: string } | undefined;
          try {
            const basename =
              modelPath
                .split(/[\\/]/)
                .pop()
                ?.replace(/\.onnx$/i, "") || "";
            const parsed = parseOnnxModelTarget(basename);
            target = { tableName: parsed.tableName, column: parsed.column };
          } catch {
            target = undefined;
          }
          return {
            success: true,
            mode: "standalone",
            inputs: metadata.inputs.map((input) => ({ ...input, ...bindingInfo(input.name, input.type) })),
            outputs: metadata.outputs,
            bindingCandidates,
            defaultOutput: {
              tableName: target?.tableName || rootTableName,
              column: target?.column || "",
              paths: findOnnxShortestForwardPaths(rootTableName, target?.tableName || rootTableName, schema),
            },
            errors: metadata.errors,
          };
        }
        const paths = {
          modelsDirectory: request.modelsDirectory || "onnx_models",
          modelsManifestPath: request.modelsManifestPath || "onnx_models/models.json",
          preprocessorManifestPath: request.preprocessorManifestPath || "onnx_models/preprocessor.json",
          preprocessorModelPath: request.preprocessorModelPath || "onnx_models/preprocessor.onnx",
        };
        validateOnnxBundlePaths(paths);
        const entries = await readEntries([paths.modelsManifestPath, paths.preprocessorManifestPath]);
        const metadata = parseOnnxBundleMetadata(
          readBytes(
            entries.get(normalizePackFilePathKey(paths.modelsManifestPath.replace(/\//g, "\\"))),
            paths.modelsManifestPath,
          ).toString("utf8"),
          readBytes(
            entries.get(normalizePackFilePathKey(paths.preprocessorManifestPath.replace(/\//g, "\\"))),
            paths.preprocessorManifestPath,
          ).toString("utf8"),
        );
        return {
          success: true,
          mode: "bundle",
          inputs: metadata.inputs.map((input) => ({ ...input, ...bindingInfo(input.name, input.type) })),
          bindingCandidates,
          models: metadata.models.map((model) => ({
            ...model,
            defaultBinding: inferOnnxOutputBinding(model, rootTableName, schema),
            paths: findOnnxShortestForwardPaths(rootTableName, model.defaultTableName, schema),
          })),
          warnings: metadata.warnings,
          errors: metadata.errors,
          preprocessorModelPath: paths.preprocessorModelPath,
        };
      } catch (error) {
        return { success: false, error: error instanceof Error ? error.message : "Unable to inspect ONNX pack" };
      }
    },
  );
  ipcMain.handle("listNativePatchFlowTemplates", async (_event, packPath: string) => {
    try {
      const native = await listNativePatchFlowTemplatesNatively(packPath, appData.currentGame);
      if (native) return native.result;
      const pack = await readPack(packPath, {
        skipParsingTables: true,
        skipSorting: true,
      });
      const nativePack: NativePatchPack = {
        path: packPath,
        pack: { path: pack.path, packedFiles: pack.packedFiles },
        priority: 0,
        displayName: pack.name,
      };
      const templates: Array<Record<string, unknown>> = [];
      const errors: Array<{ path: string; error: string }> = [];
      const entries = pack.packedFiles.filter((entry) => {
        const name = entry.name.replace(/\\/g, "/").replace(/^\/+/, "");
        return /^whmm_patch_templates\/.+\.wh3patchtemplate\.json$/i.test(name);
      });
      for (const entry of entries) {
        try {
          const template = parseNativePatchFlowTemplate(
            await readNativePatchPackEntry(nativePack, entry, 8 * 1024 * 1024),
          );
          const parameterById = new Map(
            (template.native_patch.parameters as Array<Record<string, any>>).map((parameter) => [
              parameter.id,
              parameter,
            ]),
          );
          templates.push({
            path: entry.name.replace(/\\/g, "/"),
            id: template.template.id,
            version: template.template.version,
            name: template.template.name,
            fingerprint: template.fingerprint,
            scalars: template.inputs.scalars.map((input) => {
              const parameter = parameterById.get(input.parameter)!;
              return {
                id: input.id,
                parameter: input.parameter,
                type: parameter.type,
                default: parameter.default,
                min: parameter.min,
                max: parameter.max,
                capacity: parameter.capacity,
                max_key_bytes: parameter.max_key_bytes,
              };
            }),
            tables: template.inputs.tables.map((input) => ({
              ...input,
              columns: parameterById.get(input.parameter)?.columns ?? [],
            })),
          });
        } catch (error) {
          errors.push({
            path: entry.name,
            error: error instanceof Error ? error.message : String(error),
          });
        }
      }
      templates.sort((first, second) =>
        String(first.path) < String(second.path) ? -1 : String(first.path) > String(second.path) ? 1 : 0,
      );
      return { success: true, templates, errors };
    } catch (error) {
      return {
        success: false,
        error: error instanceof Error ? error.message : "Failed to read native patch templates",
      };
    }
  });

  ipcMain.handle("readFileFromPack", async (event, packPath: string, fileName: string) => {
    try {
      console.log("readFileFromPack:", packPath, fileName);
      // The viewer's db.pack tree also contains files whose winning bytes live in another vanilla
      // pack. Resolve that source here, keeping the full payload read lazy until this request.
      const sourcePackPath = await resolveVanillaViewerFilePackPath(packPath, fileName);
      const viewerKind = getPackedFileViewerKind(fileName);
      if (!viewerKind) {
        return {
          success: false,
          error: "Unsupported file type",
        };
      }
      const file = await createMainCommands().packReadFile({
        path: sourcePackPath,
        game: appData.currentGame,
        fileName,
        wantBytes: viewerKind === "image",
        wantText: viewerKind !== "image",
      });
      if (!file.found) {
        return {
          success: false,
          error: `File "${fileName}" not found in pack`,
        };
      }
      if (viewerKind === "image") {
        if (file.bytesBase64 == null) {
          return {
            success: false,
            error: "Image data is unavailable",
          };
        }
        const image = getPackedFileImageData(Buffer.from(file.bytesBase64, "base64"), fileName);
        return {
          success: true,
          base64: image.buffer.toString("base64"),
          mimeType: image.mimeType,
        };
      }
      if (file.text == null) {
        return {
          success: false,
          error: "File has no readable content",
        };
      }
      return { success: true, text: file.text };
    } catch (error) {
      console.error("Error reading file from pack:", error);
      return {
        success: false,
        error: error instanceof Error ? error.message : "Failed to read file from pack",
      };
    }
  });
  ipcMain.handle("getFlowFilesFromPack", async (event, packPath: string) => {
    try {
      console.log("getFlowFilesFromPack:", packPath);
      // Check if there are unsaved flow files for this pack
      const unsavedFiles = appData.unsavedPacksData[packPath] || [];
      const unsavedFlowFiles = unsavedFiles.filter((file) => isPackedFlowName(file.name));
      const deletedFileKeys = new Set((appData.deletedPackFilePaths[packPath] ?? []).map(normalizePackFilePathKey));
      // Read the pack to get flow files
      const pack = await readPack(packPath, { skipParsingTables: true, readFlows: true });
      // Find all flow files in the pack
      const packFlowFiles = pack.packedFiles.filter(
        (pf) => isPackedFlowName(pf.name) && !deletedFileKeys.has(normalizePackFilePathKey(pf.name)),
      );
      const unsavedFlowKeys = new Set(unsavedFlowFiles.map((file) => normalizePackFilePathKey(file.name)));
      // Combine pack files with unsaved files (unsaved takes priority)
      const flowFiles: { name: string; content: string }[] = [];
      // Add pack flow files
      for (const file of packFlowFiles) {
        // Skip if there's an unsaved version
        if (unsavedFlowKeys.has(normalizePackFilePathKey(file.name))) continue;
        let text: string;
        if (file.text != null) {
          text = file.text;
        } else if (file.buffer) {
          text = file.buffer.toString("utf-8");
        } else {
          console.log("CANNOT GET TEXT FOR FLOW FILE");
          continue;
        }
        flowFiles.push({ name: file.name, content: text });
      }
      // Add unsaved flow files
      for (const file of unsavedFlowFiles) {
        let text: string;
        if (file.text != null) {
          text = file.text;
        } else if (file.buffer) {
          text = file.buffer.toString("utf-8");
        } else {
          continue;
        }
        flowFiles.push({ name: file.name, content: text });
      }
      return { success: true, flowFiles };
    } catch (error) {
      console.error("Error getting flow files from pack:", error);
      return {
        success: false,
        error: error instanceof Error ? error.message : "Failed to get flow files from pack",
      };
    }
  });
  ipcMain.handle("getViewerPackCatalog", async () => {
    try {
      // `allMods` is kept in sync when the main window refreshes its mod list. The fallback also
      // makes the picker useful during the short window where the viewer was opened before that
      // first refresh completed.
      const mods =
        appData.allMods.length > 0
          ? appData.allMods
          : await getMods((message) => mainWindow?.webContents.send("handleLog", message));
      // `allMods` is the disk-scan catalog and its `isEnabled` flags are not changed when the
      // renderer toggles a mod. Use the live enabled list for this field instead, otherwise the
      // viewer's enabled-mods picker is empty even while the manager has enabled mods.
      const enabledModPaths = new Set(appData.enabledMods.map((mod) => nodePath.resolve(mod.path).toLowerCase()));
      const folderPaths = appData.gamesToGameFolderPaths[appData.currentGame];
      const sourceOrder = normalizeModSourceOrder(folderPaths, appData.isFeaturesForModdersEnabled);
      const sourcePriorityById = new Map(sourceOrder.map((sourceId, index) => [sourceId, index]));
      const seenPaths = new Set<string>();
      const packs = mods
        .filter((mod) => !mod.isDeleted && !!mod.path)
        .filter((mod) => {
          const pathKey = nodePath.resolve(mod.path).toLowerCase();
          if (seenPaths.has(pathKey)) return false;
          seenPaths.add(pathKey);
          return true;
        })
        .map((mod) => ({
          path: mod.path,
          name: mod.name,
          humanName: mod.humanName,
          isEnabled: enabledModPaths.has(nodePath.resolve(mod.path).toLowerCase()),
          isInData: !!mod.isInData,
          // This is the same ordering used by resolveModsBySourcePriority: source order first,
          // then data/modding folders before the ordinary data folder. Lower is higher priority.
          priority:
            (sourcePriorityById.get(getModSourceId(mod)) ?? sourceOrder.length) * 2 +
            (getModSourceId(mod) === DATA_MOD_SOURCE_ID && mod.isInModding ? 0 : 1),
        }))
        .toSorted((first, second) => {
          const firstLabel = first.humanName?.trim() || first.name;
          const secondLabel = second.humanName?.trim() || second.name;
          return firstLabel.localeCompare(secondLabel) || first.name.localeCompare(second.name);
        });

      return { success: true, packs };
    } catch (error) {
      console.error("Error getting viewer pack catalog:", error);
      return {
        success: false,
        error: error instanceof Error ? error.message : "Failed to load mod packs",
      };
    }
  });
  ipcMain.on("cancelCompressionAnalysis", (event) => {
    const state = compressionAnalysisCancelStateByWebContentsId.get(event.sender.id);
    if (state) state.canceled = true;
  });
  ipcMain.handle(
    "startCompressionAnalysis",
    async (
      event,
      request: CompressionAnalysisRequest,
    ): Promise<import("./compressionAnalysis").CompressionAnalysisStartResponse> => {
      if (appData.currentGame !== "wh3") {
        return { accepted: false, reason: "unsupportedGame" };
      }
      const requestedPackPaths = Array.isArray(request?.packPaths)
        ? request.packPaths.filter((packPath): packPath is string => typeof packPath === "string")
        : [];
      const enabledMods = appData.enabledMods.filter((mod) => !mod.isDeleted && !!mod.path);
      if (enabledMods.length === 0 || requestedPackPaths.length === 0) {
        return { accepted: false, reason: "noEnabledMods" };
      }
      const webContentsId = event.sender.id;
      if (compressionAnalysisCancelStateByWebContentsId.has(webContentsId)) {
        return { accepted: false, busy: true, reason: "alreadyRunning" };
      }
      const normalizeRequestedPath = (packPath: string) => nodePath.resolve(packPath).toLowerCase();
      const enabledPathSet = new Set(enabledMods.map((mod) => normalizeRequestedPath(mod.path)));
      const vanillaPathSet = new Set(
        appData.vanillaPacks
          .map((pack) => normalizeRequestedPath(pack.path))
          .concat(
            [...appData.allVanillaPackNames].map((packName) => {
              const dataFolder = appData.gamesToGameFolderPaths.wh3?.dataFolder;
              return dataFolder ? normalizeRequestedPath(nodePath.join(dataFolder, packName)) : "";
            }),
          ),
      );
      const packPaths: string[] = [];
      const seenPaths = new Set<string>();
      for (const packPath of requestedPackPaths) {
        const normalizedPath = normalizeRequestedPath(packPath);
        if (
          !enabledPathSet.has(normalizedPath) ||
          vanillaPathSet.has(normalizedPath) ||
          seenPaths.has(normalizedPath)
        ) {
          continue;
        }
        seenPaths.add(normalizedPath);
        packPaths.push(packPath);
      }
      if (packPaths.length === 0) return { accepted: false, reason: "noEnabledMods" };

      const cancelState = { canceled: false };
      compressionAnalysisCancelStateByWebContentsId.set(webContentsId, cancelState);
      const sendProgress = (progress: CompressionAnalysisProgress) => {
        if (event.sender.isDestroyed()) return;
        try {
          event.sender.send("compressionAnalysisProgress", progress);
        } catch {
          // The renderer may close between the destroyed check and send.
        }
      };
      try {
        const result: CompressionAnalysisResult = await analyzeCompressionPacks(packPaths, {
          isCanceled: () => cancelState.canceled || event.sender.isDestroyed(),
          onProgress: sendProgress,
          vanillaCsv: getVanillaCompressionCsv(),
        });
        return { accepted: true, result };
      } catch (error) {
        return {
          accepted: true,
          result: {
            status: "error",
            packs: [],
            overall: {
              currentSize: 0,
              projectedSize: 0,
              bytesSaved: 0,
              wholePackPercentSaved: 0,
              projectedSizeIncludingRigidModelV2: 0,
              wholePackPercentSavedIncludingRigidModelV2: 0,
              packCount: packPaths.length,
              analyzedPackCount: 0,
              testedCount: 0,
              skippedCount: 0,
              errorCount: 1,
              acceptedCount: 0,
              sampledRejectedCount: 0,
              existing: {
                NONE: { count: 0, storedBytes: 0 },
                LZ4: { count: 0, storedBytes: 0 },
                ZSTD: { count: 0, storedBytes: 0 },
                UNKNOWN: { count: 0, storedBytes: 0 },
              },
              existingCounts: { NONE: 0, LZ4: 0, ZSTD: 0, UNKNOWN: 0 },
              existingStoredBytes: { NONE: 0, LZ4: 0, ZSTD: 0, UNKNOWN: 0 },
            },
            requestedPackCount: requestedPackPaths.length,
            error: error instanceof Error ? error.message : String(error),
          },
        };
      } finally {
        if (compressionAnalysisCancelStateByWebContentsId.get(webContentsId) === cancelState) {
          compressionAnalysisCancelStateByWebContentsId.delete(webContentsId);
        }
      }
    },
  );
  const compressPackWithAnalysis = async (
    packPath: string,
    includeRigidModelV2: boolean,
    options: { outputPath?: string; allowNoEligible?: boolean } = {},
  ): Promise<CompressPackResponse> => {
    const gameFolder = appData.gamesToGameFolderPaths.wh3?.gamePath;
    if (!gameFolder) return { success: false, error: "Set the Warhammer 3 game folder before compressing packs." };

    const normalizedPackPath = nodePath.resolve(packPath).toLowerCase();
    if (compressionPackPathsInProgress.has(normalizedPackPath)) {
      return { success: false, error: "This pack is already being compressed." };
    }
    compressionPackPathsInProgress.add(normalizedPackPath);

    try {
      // Analyze again in the main process so renderer data can never choose unsafe files/codecs.
      const analysisResult = await analyzeCompressionPacks([packPath], {
        vanillaCsv: getVanillaCompressionCsv(),
      });
      const analysis = analysisResult.packs[0];
      if (!analysis || !analysis.success) {
        return { success: false, error: analysis?.errors[0] || analysisResult.error || "Pack analysis failed." };
      }
      const hasEligibleFiles =
        analysis.acceptedCount > 0 || (includeRigidModelV2 && analysis.rigidModelV2Wins.length > 0);
      if (!hasEligibleFiles && options.allowNoEligible) {
        return {
          success: true,
          packPath: options.outputPath ?? packPath,
          originalSize: analysis.currentSize,
          compressedSize: analysis.currentSize,
          compressedFileCount: 0,
        };
      }
      return await compressAnalyzedPack(packPath, analysis, gameFolder, includeRigidModelV2, {
        outputPath: options.outputPath,
      });
    } catch (error) {
      return { success: false, error: error instanceof Error ? error.message : String(error) };
    } finally {
      compressionPackPathsInProgress.delete(normalizedPackPath);
    }
  };

  ipcMain.handle("compressPack", async (_event, request: CompressPackRequest): Promise<CompressPackResponse> => {
    if (!appData.isFeaturesForModdersEnabled) {
      return { success: false, error: "Enable Features For Modders before compressing packs." };
    }
    if (appData.currentGame !== "wh3") {
      return { success: false, error: "Pack compression is available for Warhammer 3 only." };
    }
    if (!request || typeof request.packPath !== "string" || request.packPath.trim() === "") {
      return { success: false, error: "No pack was selected." };
    }
    const normalizePackPath = (packPath: string) => nodePath.resolve(packPath).toLowerCase();
    const normalizedRequestedPath = normalizePackPath(request.packPath);
    const enabledMod = appData.enabledMods.find(
      (mod) => !mod.isDeleted && !!mod.path && normalizePackPath(mod.path) === normalizedRequestedPath,
    );
    if (!enabledMod) return { success: false, error: "Only currently enabled mod packs can be compressed." };
    const dataFolder = appData.gamesToGameFolderPaths.wh3?.dataFolder;
    const vanillaPaths = new Set(
      appData.vanillaPacks
        .map((pack) => normalizePackPath(pack.path))
        .concat(
          [...appData.allVanillaPackNames].map((packName) =>
            dataFolder ? normalizePackPath(nodePath.join(dataFolder, packName)) : "",
          ),
        ),
    );
    if (vanillaPaths.has(normalizedRequestedPath)) {
      return { success: false, error: "Vanilla packs cannot be compressed." };
    }
    const copyToDataFolder = request.copyToDataFolder === true;
    const isInDataFolder = !!dataFolder && isPathInsideFolder(enabledMod.path, dataFolder);
    const dataPackPath = dataFolder ? nodePath.join(dataFolder, nodePath.basename(enabledMod.path)) : undefined;
    const dataAlreadyContainsPack = !!dataPackPath && fs.existsSync(dataPackPath);
    if (copyToDataFolder && (isInDataFolder || dataAlreadyContainsPack)) {
      return { success: false, error: "This pack already exists in the data folder; Ctrl-click did nothing." };
    }
    if (copyToDataFolder && !dataFolder) {
      return { success: false, error: "Set the Warhammer 3 data folder before copying compressed packs." };
    }
    const outputPath = copyToDataFolder ? nodePath.join(dataFolder!, nodePath.basename(enabledMod.path)) : undefined;
    return await compressPackWithAnalysis(enabledMod.path, request.includeRigidModelV2 === true, { outputPath });
  });
  ipcMain.on("cancelGlobalSearch", (event) => {
    const state = globalSearchCancelStateByWebContentsId.get(event.sender.id);
    if (state) cancelGlobalSearchRun(state);
  });
  ipcMain.handle("runGlobalSearch", async (event, request: GlobalSearchRequest): Promise<GlobalSearchResponse> => {
    const webContentsId = event.sender.id;
    const previousStart = globalSearchStartLockByWebContentsId.get(webContentsId);
    let releaseStart!: () => void;
    let startReleased = false;
    const startGate = new Promise<void>((resolve) => {
      releaseStart = () => {
        if (startReleased) return;
        startReleased = true;
        resolve();
      };
    });
    const startLock = (previousStart ?? Promise.resolve()).then(() => startGate);
    globalSearchStartLockByWebContentsId.set(webContentsId, startLock);

    try {
      await previousStart;
      const previous = globalSearchCancelStateByWebContentsId.get(webContentsId);
      if (previous) {
        cancelGlobalSearchRun(previous);
        if (previous.done) await previous.done;
      }
    } catch (error) {
      releaseStart();
      if (globalSearchStartLockByWebContentsId.get(webContentsId) === startLock) {
        globalSearchStartLockByWebContentsId.delete(webContentsId);
      }
      throw error;
    }

    // The `global_search` request id: a newer search, "stop" and a closing viewer cancel the backend run by it.
    const cancelState: GlobalSearchRunState = { canceled: false, requestId: randomUUID() };
    globalSearchCancelStateByWebContentsId.set(webContentsId, cancelState);
    let resolveDone!: (response: GlobalSearchResponse) => void;
    cancelState.done = new Promise<GlobalSearchResponse>((resolve) => {
      resolveDone = resolve;
    });
    releaseStart();
    if (globalSearchStartLockByWebContentsId.get(webContentsId) === startLock) {
      globalSearchStartLockByWebContentsId.delete(webContentsId);
    }
    const progressThrottle = createProgressThrottle<GlobalSearchProgress>({
      isTerminal: (progress) => progress.stage === "done",
      deliver: (progress) => {
        if (event.sender.isDestroyed()) return;
        try {
          event.sender.send("setGlobalSearchProgress", progress);
        } catch {
          // The viewer may close between the destroyed check and send.
        }
      },
    });
    const sendProgress = (progress: GlobalSearchProgress) => progressThrottle.send(progress);
    const sendResults = (batch: GlobalSearchResultBatch) => {
      if (event.sender.isDestroyed()) return;
      try {
        event.sender.send("setGlobalSearchResults", batch);
      } catch {
        // The in-flight run can finish quietly after a window closes.
      }
    };

    let unsubscribe: (() => void) | undefined;
    let cancelWatchdog: ReturnType<typeof setInterval> | undefined;
    let finalResponse: GlobalSearchResponse | undefined;
    try {
      const mods =
        appData.allMods.length > 0
          ? appData.allMods
          : await getMods((message) => mainWindow?.webContents.send("handleLog", message));
      const unsavedPackPaths = new Set(
        Object.entries(appData.unsavedPacksData)
          .filter(([, files]) => files.length > 0)
          .map(([path]) => nodePath.resolve(path).toLowerCase()),
      );
      const hasUnsavedChanges = (path: string) => unsavedPackPaths.has(nodePath.resolve(path).toLowerCase());
      const catalog = {
        openPacks: appData.openViewerPackPaths.map((path) => ({
          path,
          name: nodePath.basename(path),
          hasUnsavedChanges: hasUnsavedChanges(path),
        })),
        enabledMods: appData.enabledMods
          .filter((mod) => !mod.isDeleted && !!mod.path)
          .map((mod) => ({
            path: mod.path,
            name: mod.name,
            humanName: mod.humanName,
            hasUnsavedChanges: hasUnsavedChanges(mod.path),
          })),
        allMods: mods
          .filter((mod) => !!mod.path)
          .map((mod) => ({
            path: mod.path,
            name: mod.name,
            humanName: mod.humanName,
            isDeleted: mod.isDeleted,
            hasUnsavedChanges: hasUnsavedChanges(mod.path),
          })),
      };
      const targets = resolveSearchTargets(request, catalog);
      const game = appData.currentGame;
      const needed = vanillaSourcesNeeded(targets);
      // Everything the search reads of the app is read here, in the tick `game` is, before the awaits below: the
      // folder, the vanilla pack names (so the localisation packs and the pack paths), the schema and the index request.
      const searchDataFolder = appData.gamesToGameFolderPaths[game]?.dataFolder;
      const indexRequest = captureMainVanillaPackIndexRequest();
      const searchLocPackPaths = searchDataFolder
        ? getVanillaLocalisationPackPathsFor(
            indexRequest.packNames,
            appData.currentLanguage,
            searchDataFolder,
            appData.isUsingEnglishLocalizations,
          )
        : [];
      const searchSchemaPath = getSchemaFilePath(game);

      // The vanilla caches the Rust search reads are made current here, in TypeScript, and passed by path. A cache
      // that is unavailable is left out; Rust then reports the usual warning for it.
      let vanillaDbCachePath: string | undefined;
      if (needed.db && !cancelState.canceled) {
        // Only while the current game is still the search's game: the reader belongs to the current game.
        vanillaDbCachePath = await getFeatureDbCachePath(game);
      }
      let vanillaLocCachePath: string | undefined;
      if (needed.loc && !cancelState.canceled) {
        if (searchDataFolder && !cancelState.canceled) {
          vanillaLocCachePath = await ensureMainVanillaLocCachePath({
            game,
            packPaths: searchLocPackPaths,
            shouldCancel: () => cancelState.canceled,
          });
        }
      }
      // The index is resolved once, and only when a vanilla files target needs it; otherwise Rust is given null.
      let vanillaPackIndex: VanillaPackIndexArg | null = null;
      if (needed.files && !cancelState.canceled) {
        vanillaPackIndex = (await resolveMainVanillaPackIndex(indexRequest)).arg;
      }

      if (cancelState.canceled) {
        finalResponse = canceledGlobalSearchResponse(request.searchId);
        return finalResponse;
      }

      unsubscribe = subscribeBackendEvents(
        createGlobalSearchEventListener(cancelState.requestId, { onProgress: sendProgress, onResults: sendResults }),
      );
      // A cancel that lands before the backend has registered the request id is a no-op there; repeat it until the
      // run ends.
      cancelWatchdog = setInterval(() => {
        if (cancelState.canceled) getMainBackend().cancel(cancelState.requestId);
      }, 100);
      const response = await createMainCommands().globalSearch(
        buildGlobalSearchArgs({
          request,
          targets,
          game,
          schemaPath: searchSchemaPath,
          vanillaDbCachePath,
          vanillaLocCachePath,
          vanillaPackIndex,
          vanillaPackPathsInLoadOrder: getMainVanillaPackPaths(indexRequest),
        }),
        cancelState.requestId,
      );
      finalResponse = toGlobalSearchResponse(response);
      return finalResponse;
    } catch (error) {
      // A cancelled run still returns `canceled: true` from Rust; this is only a failure (the missing-addon error too).
      finalResponse = failedGlobalSearchResponse(
        request.searchId,
        cancelState.canceled,
        error instanceof Error ? error.message : String(error),
      );
      return finalResponse;
    } finally {
      if (cancelWatchdog) clearInterval(cancelWatchdog);
      unsubscribe?.();
      // A run that ends without a "done" report - the error path - can leave a coalesced update
      // queued, which would land after the response the panel has already settled on.
      progressThrottle.cancel();
      if (globalSearchCancelStateByWebContentsId.get(webContentsId) === cancelState) {
        globalSearchCancelStateByWebContentsId.delete(webContentsId);
      }
      resolveDone(finalResponse ?? failedGlobalSearchResponse(request.searchId, cancelState.canceled, "Search ended."));
    }
  });
  ipcMain.handle("getFlowPackCatalog", async () => {
    const mods = appData.allMods.filter((mod) => !mod.isDeleted && !!mod.path);
    const enabledModPaths = new Set(appData.enabledMods.map((mod) => nodePath.resolve(mod.path)));
    const entries: FlowPackCatalogEntry[] = [];
    const seenPaths = new Set<string>();

    for (const mod of mods) {
      const resolvedPath = nodePath.resolve(mod.path);
      if (seenPaths.has(resolvedPath)) continue;
      seenPaths.add(resolvedPath);

      const unsavedFlowFiles = appData.unsavedPacksData[mod.path] ?? [];
      const deletedFileKeys = new Set((appData.deletedPackFilePaths[mod.path] ?? []).map(normalizePackFilePathKey));
      let hasFlows = unsavedFlowFiles.some((file) => isPackedFlowName(file.name));
      const retainedPack = appData.packsData.find((pack) => nodePath.resolve(pack.path) === resolvedPath);
      if (!hasFlows && retainedPack) {
        hasFlows = retainedPack.packedFiles.some(
          (file) => isPackedFlowName(file.name) && !deletedFileKeys.has(normalizePackFilePathKey(file.name)),
        );
      }

      // Only enabled packs need an accurate answer for the promoted group. Other packs stay in the
      // complete list and are inspected when selected, avoiding a header read for every disabled mod.
      const isEnabled = enabledModPaths.size > 0 ? enabledModPaths.has(resolvedPath) : !!mod.isEnabled;
      if (!hasFlows && isEnabled) {
        try {
          const pack = await readPack(mod.path, { skipParsingTables: true });
          hasFlows = pack.packedFiles.some(
            (file) => isPackedFlowName(file.name) && !deletedFileKeys.has(normalizePackFilePathKey(file.name)),
          );
        } catch (error) {
          console.error(`Failed to inspect pack for flows: ${mod.path}`, error);
        }
      }

      entries.push({
        path: mod.path,
        name: mod.name,
        humanName: mod.humanName,
        isEnabled,
        hasFlows,
        isInData: mod.isInData,
      });
    }

    return { success: true, packs: orderFlowPackCatalog(entries) };
  });
  ipcMain.handle(
    "saveFlowToPack",
    async (event, packPath: string, flowName: string, flowData: string, overwriteExisting = false) => {
      try {
        if (!packPath) return { success: false, error: "No target pack selected" };
        const normalizedFlowName = normalizePackedFlowName(flowName);
        if (!normalizedFlowName) {
          return { success: false, error: "Enter a valid flow name" };
        }

        const normalizedPackPath = packPath.toLowerCase().endsWith(".pack") ? packPath : `${packPath}.pack`;
        // Match Buffer.from(flowData, "utf8") semantics before crossing JSON/Rust, including lone UTF-16 units.
        const committedFlowText = Buffer.from(flowData, "utf8").toString("utf8");
        await fsExtra.ensureDir(nodePath.dirname(normalizedPackPath));
        const written = await createMainCommands().packWriteCommittedFlow({
          path: normalizedPackPath,
          game: appData.currentGame,
          name: normalizedFlowName,
          text: committedFlowText,
          overwriteExisting: !!overwriteExisting,
        });
        if (written.alreadyExists) {
          return {
            success: false,
            alreadyExists: true,
            packPath: normalizedPackPath,
            flowName: written.flowName,
          };
        }
        const flowNameToWrite = written.flowName;
        await invalidateAfterPackWrite(normalizedPackPath);
        await stagePackOperations(
          normalizedPackPath,
          [{ kind: "upsertText", name: flowNameToWrite, text: committedFlowText }],
          [],
          true,
        );

        return {
          success: true,
          packPath: normalizedPackPath,
          flowName: flowNameToWrite,
        };
      } catch (error) {
        console.error("Error saving flow directly to pack:", error);
        return {
          success: false,
          error: error instanceof Error ? error.message : "Failed to save flow to pack",
        };
      }
    },
  );
  ipcMain.on("readAppConfig", async () => {
    let doesConfigExist = true;
    try {
      try {
        const appState = await readConfig();
        mainWindow?.webContents.send("fromAppConfig", appState);
        const nextUseEnglishLocalizations = !!appState.isUsingEnglishLocalizations;
        if (appData.isUsingEnglishLocalizations !== nextUseEnglishLocalizations) {
          invalidateTechnologyData();
        }
        appData.isUsingEnglishLocalizations = nextUseEnglishLocalizations;
        console.log("appState.currentLanguage:", appState.currentLanguage);
        if (appState.currentLanguage) {
          const languageInConfig = appState.currentLanguage || "en";
          if (i18n.language != languageInConfig || appData.currentLanguage != languageInConfig) {
            appData.currentLanguage = languageInConfig;
            i18n.changeLanguage(languageInConfig).then(() => {
              mainWindow?.webContents.send("setCurrentLanguage", languageInConfig);
            });
          }
        }
      } catch (err) {
        mainWindow?.webContents.send("failedReadingConfig");
        if (err instanceof Error) console.log(err.message);
        doesConfigExist = false;
      }
      const gamesToCheck = doesConfigExist ? [appData.currentGame] : supportedGames;
      for (const game of gamesToCheck) {
        console.log(`checking game: ${game}`);
        const dataFolder = appData.gamesToGameFolderPaths[game].dataFolder;
        const contentFolder = appData.gamesToGameFolderPaths[game].contentFolder;
        const gamePath = appData.gamesToGameFolderPaths[game].gamePath;
        if (!gamePath || !contentFolder || !dataFolder) {
          await getFolderPaths(log, game);
        }
        if (appData.gamesToGameFolderPaths[game].contentFolder) {
          appData.currentGame = game;
          initializeAllSchemaForGame(game);
          break;
        }
      }
      let modsToImport: string[] | undefined;
      if (!doesConfigExist) {
        try {
          const gamePath = appData.gamesToGameFolderPaths[appData.currentGame].gamePath;
          if (gamePath) {
            const usedModsFilePath = nodePath.join(gamePath, "used_mods.txt");
            const encoding = appData.currentGame == "shogun2" ? "utf16le" : "utf8";
            const usedModsData = await fs.promises.readFile(usedModsFilePath, encoding);
            modsToImport = parseUsedMods(usedModsData);
          }
        } catch {
          // Ignore a missing used_mods fallback file.
        }
      }
      getAllMods(
        modsToImport
          ? () => {
              console.log("config doesn't exist, importing mods from used_mods.txt:", modsToImport);
              mainWindow?.webContents.send("importModsFromUsedMods", modsToImport);
            }
          : undefined,
      );
    } finally {
      const contentFolder = appData.gamesToGameFolderPaths[appData.currentGame].contentFolder;
      const gamePath = appData.gamesToGameFolderPaths[appData.currentGame].gamePath;
      console.log("SENDING setAppFolderPaths", gamePath, contentFolder);
      mainWindow?.webContents.send("setAppFolderPaths", {
        ...appData.gamesToGameFolderPaths[appData.currentGame],
        gamePath: gamePath || "",
        contentFolder: contentFolder || "",
      } as GameFolderPaths);
      if (!doesConfigExist) {
        mainWindow?.webContents.send("setCurrentGame", { game: appData.currentGame } satisfies SetCurrentGamePayload);
      }
      mainWindow?.webContents.send("setCurrentLanguage", appData.currentLanguage);
    }
    console.log(
      "NUM MODS IN APPDATA",
      appData.currentGame,
      appData.gameToConfig[appData.currentGame]?.currentPreset.mods.length,
    );
    // for testing, automatically opens db.pack
    if (appData.startArgs.includes("-testDBClone")) {
      if (appData.gamesToGameFolderPaths[appData.currentGame].dataFolder)
        ipcMain.emit(
          "requestOpenModInViewer",
          null,
          nodePath.join(appData.gamesToGameFolderPaths[appData.currentGame].dataFolder!, "db.pack"),
        );
    }
  });
  ipcMain.on("selectContentFolder", async (event, requestedGame: SupportedGames | undefined) => {
    try {
      if (!mainWindow) return;
      const dialogReturnValue = await showOpenDialog(mainWindow, {
        properties: ["openDirectory", "showHiddenFiles"],
      });
      if (!dialogReturnValue.canceled) {
        const contentFolderPath = dialogReturnValue.filePaths[0];
        const game = requestedGame || appData.currentGame;
        appData.gamesToGameFolderPaths[game].contentFolder = contentFolderPath;
        mainWindow?.webContents.send("setContentFolder", contentFolderPath);
        refreshModsIfFoldersValid(requestedGame);
      }
    } catch (e) {
      console.log(e);
    }
  });
  ipcMain.on("selectWarhammer3Folder", async (event, requestedGame: SupportedGames | undefined) => {
    try {
      if (!mainWindow) return;
      const dialogReturnValue = await showOpenDialog(mainWindow, {
        properties: ["openDirectory", "showHiddenFiles"],
      });
      if (!dialogReturnValue.canceled) {
        const wh3FolderPath = dialogReturnValue.filePaths[0];
        const game = requestedGame || appData.currentGame;
        appData.gamesToGameFolderPaths[game].gamePath = wh3FolderPath;
        appData.gamesToGameFolderPaths[game].dataFolder = nodePath.join(wh3FolderPath, "/data/");
        mainWindow?.webContents.send("setWarhammer3Folder", wh3FolderPath);
        if (appData.gamesToGameFolderPaths[game].gamePath == undefined) return;
        const calculatedContentPath = nodePath.join(
          appData.gamesToGameFolderPaths[game].gamePath as string,
          "..",
          "..",
          "workshop",
          "content",
          gameToSteamId[game],
        );
        if (fs.existsSync(calculatedContentPath)) {
          appData.gamesToGameFolderPaths[game].contentFolder = calculatedContentPath;
          mainWindow?.webContents.send("setContentFolder", calculatedContentPath);
        }
        refreshModsIfFoldersValid(requestedGame);
      }
    } catch (e) {
      console.log(e);
    }
  });
  const getCurrentGameFolder = () => appData.gamesToGameFolderPaths[appData.currentGame]?.gamePath;
  const isCurrentGameRunning = async () => {
    if (appData.isWH3Running) return true;
    try {
      return (await findGameProcessIds(gameToProcessName[appData.currentGame])).length > 0;
    } catch (error) {
      console.warn("Could not check whether the game is running before Workshop staging cleanup:", error);
      return false;
    }
  };
  ipcMain.handle("getWorkshopModStagingInfo", async () => {
    const gamePath = getCurrentGameFolder();
    if (!gamePath) return { success: true, size: 0, hasContents: false };

    try {
      return { success: true, ...(await getWorkshopModStagingFolderInfo(gamePath)) };
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      const message = i18n.t("automaticWorkshopStagingFolderSizeFailed", { error: detail });
      console.error(message, error);
      return { success: false, size: 0, hasContents: false, error: message };
    }
  });
  ipcMain.handle("clearWorkshopModStaging", async () => {
    const gamePath = getCurrentGameFolder();
    if (!gamePath) {
      const message = i18n.t("automaticWorkshopStagingClearFailed", { error: "No game folder is configured." });
      reportWorkshopCleanupWarning(message);
      return { success: false, code: "CLEANUP_FAILED", error: message };
    }

    if (await isCurrentGameRunning()) {
      const message = i18n.t("automaticWorkshopStagingGameRunning");
      reportWorkshopCleanupWarning(message);
      return { success: false, code: "GAME_RUNNING", error: message };
    }

    try {
      const removed = await cleanupWorkshopModStaging(gamePath);
      if (appData.workshopStagingCleanupGamePath === gamePath) {
        appData.workshopStagingCleanupPending = false;
        appData.workshopStagingCleanupGamePath = undefined;
      }
      return { success: true, removed };
    } catch (error) {
      if (await isCurrentGameRunning()) {
        const message = i18n.t("automaticWorkshopStagingGameRunning");
        reportWorkshopCleanupWarning(message, error);
        return { success: false, code: "GAME_RUNNING", error: message };
      }

      const detail = error instanceof Error ? error.message : String(error);
      const message = i18n.t("automaticWorkshopStagingClearFailed", { error: detail });
      reportWorkshopCleanupWarning(message, error);
      return { success: false, code: "CLEANUP_FAILED", error: message };
    }
  });
  ipcMain.handle("getSteamCollectionName", async (event, steamCollectionURL: string) => {
    try {
      console.log("getting steamCollectionURL name:", steamCollectionURL);
      const res = await fetch(steamCollectionURL);
      const cheerioObj = cheerio.load(await res.text());
      const collectionTitle = cheerioObj(".collectionHeaderContent").find(".workshopItemTitle").text();
      console.log("collection title:", collectionTitle);
      return collectionTitle;
    } catch (e) {
      console.log(e);
    }
    return "";
  });
  ipcMain.handle("translate", async (event, translationId: string, options?: Record<string, string | number>) => {
    if (i18n.language != appData.currentLanguage) {
      await i18n.changeLanguage(appData.currentLanguage);
    }
    return i18n.t(translationId, options);
  });
  ipcMain.handle(
    "translateAll",
    async (event, translationIdsWithOptions: Record<string, Record<string, string | number>>) => {
      if (i18n.language != appData.currentLanguage) {
        await i18n.changeLanguage(appData.currentLanguage);
      }
      const translated: Record<string, string> = {};
      for (const id of Object.keys(translationIdsWithOptions)) {
        translated[id] = i18n.t(id, translationIdsWithOptions[id]);
      }
      return translated;
    },
  );
  ipcMain.handle("translateAllStatic", async (event, translationIds: Record<string, string | number>) => {
    console.log("translateAllStatic handler, language is", i18n.language);
    if (i18n.language != appData.currentLanguage) {
      await i18n.changeLanguage(appData.currentLanguage);
    }
    const translated: Record<string, string> = {};
    for (const id of Object.keys(translationIds)) {
      const text = i18n.t(id);
      // The renderer sends its bundled English strings. A key the main process has not loaded
      // (the locale files are read once at startup) comes back as the key itself; show the English
      // text instead of the raw key.
      const fallback = translationIds[id];
      translated[id] = text === id && typeof fallback === "string" ? fallback : text;
    }
    return translated;
  });
  // The `compat_check` request of the check in flight, so a newer request can cancel it.
  let activeCompatCheckRequestId: string | undefined;
  ipcMain.on("getCompatData", async (event, mods: Mod[]) => {
    console.log("SET PACK COLLISIONS");
    const dataFolder = appData.gamesToGameFolderPaths[appData.currentGame].dataFolder;
    if (!dataFolder) return;
    const vanillaPackPaths = getCompatVanillaPackPaths(dataFolder);
    const compatSignature = await buildCompatCheckSignature(mods, vanillaPackPaths);
    if (compatSignature && compatCheckCache?.signatureHash === compatSignature) {
      console.log("getCompatData: cache hit, sending cached collisions");
      mainWindow?.webContents.send("setPackCollisions", compatCheckCache.packCollisions);
      return;
    }
    // The Rust engine (`compat_check`) reads the packs itself, in the order of `mods`, and keeps a per-pack
    // analysis cache of its own. Nothing is retained in appData.packsData / vanillaPacks for it.
    const requestId = randomUUID();
    if (activeCompatCheckRequestId) getMainBackend().cancel(activeCompatCheckRequestId);
    activeCompatCheckRequestId = requestId;
    const game = appData.currentGame;
    const unsubscribe = subscribeBackendEvents(
      createCompatProgressListener(requestId, (progress) => {
        mainWindow?.webContents.send("setPackCollisionsCheckProgress", progress);
      }),
    );
    try {
      // Opens (or builds) the vanilla DB cache and checks it against the current db.pack, so the engine never
      // reads a stale one.
      const vanillaDbCachePath = await getMainVanillaDbCachePath(game);
      const { loadWarnings, ...packCollisions } = await createMainCommands().compatCheck(
        buildCompatCheckArgs({
          mods,
          vanillaPackPaths,
          game,
          schemaPath: getSchemaFilePath(game),
          vanillaDbCachePath,
          isCompatCheckingVanillaPacks: appData.isCompatCheckingVanillaPacks,
          allVanillaPackNames: appData.allVanillaPackNames,
          analysisCachePath: nodePath.join(app.getPath("userData"), compatAnalysisCacheFileName(game)),
          appVersion: app.getVersion(),
        }),
        requestId,
      );
      for (const warning of loadWarnings) {
        console.warn(`getCompatData: ${warning}`);
        mainWindow?.webContents.send("handleLog", warning);
      }
      // `PackCollisions` has the same shape on both sides; the JSON was parsed once, by the typed command.
      const result = packCollisions as PackCollisions;
      if (compatSignature) {
        compatCheckCache = {
          signatureHash: compatSignature,
          createdAt: Date.now(),
          packCollisions: result,
        };
      }
      mainWindow?.webContents.send("setPackCollisions", result);
    } catch (error) {
      // A newer request cancelled this one and will answer for itself.
      if (error instanceof BackendCommandError && error.code === "CANCELLED") return;
      const message = error instanceof Error ? error.message : String(error);
      console.error("getCompatData failed:", error);
      mainWindow?.webContents.send("handleLog", `Compatibility check failed: ${message}`);
      mainWindow?.webContents.send("addToast", {
        type: "warning",
        messages: [`Compatibility check failed: ${message}`],
        startTime: Date.now(),
      } as Toast);
      // A new result object is what ends the panel's "checking" state.
      mainWindow?.webContents.send("setPackCollisions", emptyPackCollisions());
    } finally {
      unsubscribe();
      if (activeCompatCheckRequestId === requestId) activeCompatCheckRequestId = undefined;
    }
  });
  const reportFileOperationFailures = (operation: string, failures: unknown[]) => {
    if (failures.length === 0) return;

    for (const failure of failures) {
      const message = failure instanceof Error ? failure.message : String(failure);
      mainWindow?.webContents.send("handleLog", `${operation} failed: ${message}`);
    }
    mainWindow?.webContents.send("addToast", {
      type: "warning",
      messages: [`${operation} failed for ${failures.length} file(s).`],
      startTime: Date.now(),
    } as Toast);
  };
  /** The current game's configured roots for user-mod deletes; compared lexically, never realpath'ed. */
  const currentDeleteRoots = (): DeleteRoots => {
    const folders = appData.gamesToGameFolderPaths[appData.currentGame];
    return {
      gamePath: folders?.gamePath,
      dataFolder: folders?.dataFolder,
      contentFolder: folders?.contentFolder,
      customModFolders: (folders?.customModFolders ?? []).map((folder) => folder.path),
      protectedFolders: [app.getPath("userData")],
    };
  };
  const reportRefusedDelete = (operation: string, subject: string, reason: string) => {
    const message = `${operation} refused for ${subject}: ${reason}`;
    mainWindow?.webContents.send("handleLog", message);
    mainWindow?.webContents.send("addToast", { type: "warning", messages: [message], startTime: Date.now() } as Toast);
  };
  const reportFailedDelete = (operation: string, outcome: DeleteOutcome, subject: string) => {
    if (!outcome.ok) reportRefusedDelete(operation, subject, outcome.reason);
  };
  /** Removes `<content>\<numeric id>` of a resolved Workshop mod; any other folder is left alone and logged. */
  const deleteWorkshopFolderChecked = async (operation: string, listed: Mod, game: string) => {
    if (appData.currentGame !== game) {
      mainWindow?.webContents.send("handleLog", `${operation}: the game changed, ${listed.name} was left alone`);
      return;
    }
    const folderName = nodePath.basename(nodePath.dirname(listed.path));
    if (!/^\d+$/.test(folderName)) {
      mainWindow?.webContents.send(
        "handleLog",
        `${operation}: the folder "${folderName}" is not a numeric Workshop id, so only the Steam call was made and the folder was left alone`,
      );
      return;
    }
    reportFailedDelete(operation, await removeWorkshopFolder(listed, currentDeleteRoots()), listed.name);
  };
  ipcMain.on("copyToData", async (event, modPathsToCopy?: string[]) => {
    try {
      const gamePath = appData.gamesToGameFolderPaths[appData.currentGame].gamePath;
      if (!gamePath) return;
      console.log("copyToData: modPathsToCopy:", modPathsToCopy);
      const mods = await getMods(log);
      let withoutDataMods = mods.filter((mod) => !mod.isInData);
      if (modPathsToCopy) {
        withoutDataMods = withoutDataMods.filter((mod) =>
          modPathsToCopy.some((modPathToCopy) => modPathToCopy == mod.path),
        );
      }
      for (const mod of withoutDataMods) {
        mainWindow?.webContents.send("handleLog", `COPYING ${mod.path} to ${gamePath}\\data\\${mod.name}`);
      }
      const outcomes = await modFileActionsNative.commands().copyMany(
        withoutDataMods.map((mod) => ({ source: mod.path, dest: nodePath.join(gamePath, "data", mod.name) })),
        COPY_CONCURRENCY,
      );
      reportFileOperationFailures(
        "Copy to Data",
        outcomes.filter((outcome) => outcome !== undefined),
      );
    } catch (error) {
      reportFileOperationFailures("Copy to Data", [error]);
    }
  });
  const normalizeComparablePath = (folderPath: string) => {
    const normalizedPath = nodePath.resolve(folderPath);
    return process.platform === "win32" ? normalizedPath.toLowerCase() : normalizedPath;
  };
  const sourcePathsOverlap = (firstPath: string, secondPath: string) => {
    const first = normalizeComparablePath(firstPath);
    const second = normalizeComparablePath(secondPath);
    const firstToSecond = nodePath.relative(first, second);
    const secondToFirst = nodePath.relative(second, first);
    const isInside = (relativePath: string) =>
      relativePath === "" || (!relativePath.startsWith("..") && !nodePath.isAbsolute(relativePath));
    return isInside(firstToSecond) || isInside(secondToFirst);
  };
  const validateCustomModFolders = async (game: SupportedGames, customFolders: CustomModFolder[]) => {
    const gameFolderPaths = appData.gamesToGameFolderPaths[game];
    const existingCustomIds = new Set((gameFolderPaths.customModFolders || []).map((folder) => folder.id));
    const seenIds = new Set<string>();
    const paths: Array<{ id: string; path: string }> = [];
    if (gameFolderPaths.dataFolder) paths.push({ id: DATA_MOD_SOURCE_ID, path: gameFolderPaths.dataFolder });
    if (gameFolderPaths.contentFolder) {
      paths.push({ id: WORKSHOP_MOD_SOURCE_ID, path: gameFolderPaths.contentFolder });
    }

    for (const folder of customFolders) {
      if (!folder.id || !folder.path) return "Custom mod folders must have an ID and path.";
      if (seenIds.has(folder.id)) return `Duplicate custom folder ID: ${folder.id}`;
      seenIds.add(folder.id);
      if (!existingCustomIds.has(folder.id)) {
        const [stat] = await modFileActionsNative.commands().statKinds([folder.path]);
        if (stat.kind === "file") return `Not a directory: ${folder.path}`;
        if (stat.kind !== "directory") return `Folder does not exist: ${folder.path}`;
      }
      const overlappingSource = paths.find((source) => sourcePathsOverlap(source.path, folder.path));
      if (overlappingSource) return `Folder overlaps another mod source: ${overlappingSource.path}`;
      paths.push(folder);
    }
    return undefined;
  };
  ipcMain.handle(
    "updateCustomModSources",
    async (event, data: { game: SupportedGames; customModFolders: CustomModFolder[]; modSourceOrder: string[] }) => {
      const error = await validateCustomModFolders(data.game, data.customModFolders);
      if (error) return { success: false, error };

      const folderPaths = appData.gamesToGameFolderPaths[data.game];
      const didFolderListChange =
        JSON.stringify(folderPaths.customModFolders || []) !== JSON.stringify(data.customModFolders);
      folderPaths.customModFolders = data.customModFolders;
      folderPaths.modSourceOrder = normalizeModSourceOrder(
        { ...folderPaths, modSourceOrder: data.modSourceOrder },
        appData.isFeaturesForModdersEnabled,
      );
      if (data.game === appData.currentGame) {
        mainWindow?.webContents.send("setAppFolderPaths", folderPaths);
        if (didFolderListChange) await getAllMods();
      }
      return { success: true, folderPaths };
    },
  );
  ipcMain.handle("getCustomModFolderStatuses", async (event, folderPaths: string[]) => {
    const stats = await modFileActionsNative.commands().statKinds(folderPaths);
    return Object.fromEntries(folderPaths.map((folderPath, index) => [folderPath, stats[index].kind === "directory"]));
  });
  ipcMain.handle(
    "copyModsToNewCustomFolder",
    async (event, data: { destinationPath: string; modPaths: string[]; overwrite: boolean }) => {
      if (data.modPaths.length === 0) return { success: false, error: "No mods selected." };
      const game = appData.currentGame;
      const folderPaths = appData.gamesToGameFolderPaths[game];
      const candidateFolder = { id: `custom-${randomUUID()}`, path: data.destinationPath };
      const validationError = await validateCustomModFolders(game, [
        ...(folderPaths.customModFolders || []),
        candidateFolder,
      ]);
      if (validationError) return { success: false, error: validationError };

      if (appData.currentGame !== game) return { success: false, error: "The current game changed." };

      const failed: Array<{ path: string; error: string }> = [];
      const sourceMods: Mod[] = [];
      for (const modPath of data.modPaths) {
        const mod = findListedPack(appData.allMods, modPath);
        if (mod) {
          sourceMods.push(mod);
        } else {
          failed.push({ path: modPath, error: "Mod is no longer in the current mod list." });
        }
      }
      if (sourceMods.length === 0) return { success: false, error: "No mods could be copied.", failed };

      const actions = modFileActionsNative.commands();
      const modNames = sourceMods.map((mod) => nodePath.basename(mod.path));
      const destinationStats = await actions.statKinds(
        modNames.map((modName) => nodePath.join(data.destinationPath, modName)),
      );
      if (appData.currentGame !== game) return { success: false, error: "The current game changed." };
      const conflicts = modNames.filter((_modName, index) => statExists(destinationStats[index]));
      if (conflicts.length > 0 && !data.overwrite) {
        return { success: false, requiresConfirmation: true, conflicts };
      }

      const copied: string[] = [];
      for (const sourceMod of sourceMods) {
        const modPath = sourceMod.path;
        try {
          const modName = nodePath.basename(modPath);
          await actions.copy(modPath, nodePath.join(data.destinationPath, modName));
          copied.push(modName);
          if (sourceMod.imgPath && statExists((await actions.statKinds([sourceMod.imgPath]))[0])) {
            const thumbnailExtension = nodePath.extname(sourceMod.imgPath).toLowerCase();
            if (thumbnailExtension === ".png" || thumbnailExtension === ".jpg") {
              const thumbnailName = `${nodePath.basename(modName, nodePath.extname(modName))}${thumbnailExtension}`;
              try {
                await actions.copy(sourceMod.imgPath, nodePath.join(data.destinationPath, thumbnailName));
              } catch (error) {
                failed.push({
                  path: sourceMod.imgPath,
                  error: error instanceof Error ? error.message : "Unknown thumbnail copy error",
                });
              }
            }
          }
        } catch (error) {
          failed.push({
            path: modPath,
            error: error instanceof Error ? error.message : "Unknown copy error",
          });
        }
      }

      if (copied.length === 0) return { success: false, error: "No mods could be copied.", failed };

      folderPaths.customModFolders = [...(folderPaths.customModFolders || []), candidateFolder];
      folderPaths.modSourceOrder = insertCustomSourceAfterData(
        normalizeModSourceOrder(folderPaths, appData.isFeaturesForModdersEnabled),
        candidateFolder.id,
      );
      mainWindow?.webContents.send("setAppFolderPaths", folderPaths);
      await getAllMods();
      return { success: true, copied, failed, folderPaths };
    },
  );
  ipcMain.handle(
    "syncWorkshopModsToCustomFolder",
    async (event, data: { customSourceId: string; enabledWorkshopModNames: string[] }) => {
      const folderPaths = appData.gamesToGameFolderPaths[appData.currentGame];
      const customFolder = (folderPaths.customModFolders || []).find((folder) => folder.id === data.customSourceId);
      if (!customFolder) return { success: false, error: "Custom mod folder not found." };
      const actions = modFileActionsNative.commands();
      const [customFolderStat] = await actions.statKinds([customFolder.path]);
      if (customFolderStat.kind === "file") return { success: false, error: "Custom mod folder is not a directory." };
      if (customFolderStat.kind !== "directory") return { success: false, error: "Custom mod folder does not exist." };

      const knownMods = await getMods(log);
      const syncItems = getWorkshopModSyncItems(knownMods, customFolder.id, data.enabledWorkshopModNames);
      const updated: string[] = [];
      const added: string[] = [];
      const failed: Array<{ path: string; error: string }> = [];

      for (const { workshopMod, customMod } of syncItems) {
        const destinationPackPath = customMod?.path || nodePath.join(customFolder.path, workshopMod.name);
        try {
          await actions.copy(workshopMod.path, destinationPackPath);
          (customMod ? updated : added).push(workshopMod.name);

          if (workshopMod.imgPath && statExists((await actions.statKinds([workshopMod.imgPath]))[0])) {
            const thumbnailExtension = nodePath.extname(workshopMod.imgPath).toLowerCase();
            if (thumbnailExtension === ".png" || thumbnailExtension === ".jpg") {
              const thumbnailName = `${nodePath.basename(
                destinationPackPath,
                nodePath.extname(destinationPackPath),
              )}${thumbnailExtension}`;
              try {
                await actions.copy(
                  workshopMod.imgPath,
                  nodePath.join(nodePath.dirname(destinationPackPath), thumbnailName),
                );
              } catch (error) {
                failed.push({
                  path: workshopMod.imgPath,
                  error: error instanceof Error ? error.message : "Unknown thumbnail copy error",
                });
              }
            }
          }
        } catch (error) {
          failed.push({
            path: workshopMod.path,
            error: error instanceof Error ? error.message : "Unknown copy error",
          });
        }
      }

      if (updated.length > 0 || added.length > 0) await getAllMods();
      return { success: true, updated, added, failed };
    },
  );
  ipcMain.on("copyToDataAsSymbolicLink", async (event, modPathsToCopy?: string[]) => {
    try {
      console.log("copyToDataAsSymbolicLink modPathsToCopy:", modPathsToCopy);
      const mods = await getMods(log);
      let withoutDataMods = mods.filter((mod) => !mod.isInData);
      if (modPathsToCopy) {
        withoutDataMods = withoutDataMods.filter((mod) =>
          modPathsToCopy.some((modPathToCopy) => modPathToCopy == mod.path),
        );
      }
      const gamePath = appData.gamesToGameFolderPaths[appData.currentGame].gamePath;
      if (!gamePath) return;
      const actions = modFileActionsNative.commands();
      const results = await Promise.allSettled(
        withoutDataMods.map(async (mod) => {
          const destinationPath = nodePath.join(gamePath, "data", mod.name);
          mainWindow?.webContents.send(
            "handleLog",
            `CREATING SYMLINK of ${mod.path} to ${gamePath}\\data\\${mod.name}`,
          );
          await actions.symlink(mod.path, destinationPath);
          return destinationPath;
        }),
      );
      const pathsOfNewSymLinks: string[] = [];
      const failures: unknown[] = [];
      for (const result of results) {
        if (result.status === "fulfilled") pathsOfNewSymLinks.push(result.value);
        else failures.push(result.reason);
      }
      reportFileOperationFailures("Create symbolic links in Data", failures);
      // Should be tracked automatically by the data watcher, but chokidar can choke on symlinks here.
      await Promise.all(pathsOfNewSymLinks.map((path) => onNewPackFound(path)));
    } catch (error) {
      reportFileOperationFailures("Create symbolic links in Data", [error]);
    }
  });
  ipcMain.on("cleanData", async () => {
    try {
      const mods = await getMods(log);
      mods.forEach((mod) => {
        if (mod.isInData) mainWindow?.webContents.send("handleLog", `is in data ${mod.name}`);
      });
      const modsInBothPlaces = mods.filter(
        (mod) =>
          mod.isInData &&
          !mod.isInModding &&
          mods.find((modSecond) => !modSecond.isInData && !modSecond.isInData && modSecond.name === mod.name),
      );
      const results = await Promise.allSettled(
        modsInBothPlaces.map(async (mod) => {
          mainWindow?.webContents.send("handleLog", `DELETING ${mod.path}`);
          const outcome = await removeDataEntry(mod.path, currentDeleteRoots(), false);
          if (!outcome.ok) throw new Error(`${mod.name}: ${outcome.reason}`);
        }),
      );
      reportFileOperationFailures(
        "Clean Data",
        results.filter((result) => result.status === "rejected").map((result) => result.reason),
      );
    } catch (error) {
      reportFileOperationFailures("Clean Data", [error]);
    }
    // Clear whmm_overwrites directory
    try {
      const gamePath = appData.gamesToGameFolderPaths[appData.currentGame]?.gamePath;
      if (gamePath) {
        const overwritesDirPath = nodePath.join(gamePath, "whmm_overwrites");
        if (fsExtra.existsSync(overwritesDirPath)) {
          console.log(`DELETING whmm_overwrites directory: ${overwritesDirPath}`);
          await removeHelperFolder(overwritesDirPath);
          console.log("Successfully cleared whmm_overwrites");
        }
      }
    } catch (error) {
      console.log(`Error clearing whmm_overwrites: ${error instanceof Error ? error.message : "Unknown error"}`);
    }
    // getAllMods();
  });
  ipcMain.on("cleanSymbolicLinksInData", async () => {
    try {
      const mods = await getMods(log);
      const symLinksToDelete = mods.filter((mod) => mod.isInData && mod.isSymbolicLink);
      console.log("symLinksToDelete", symLinksToDelete);
      const results = await Promise.allSettled(
        symLinksToDelete.map(async (mod) => {
          mainWindow?.webContents.send("handleLog", `DELETING SYMLINK ${mod.path}`);
          const outcome = await removeDataEntry(mod.path, currentDeleteRoots(), true);
          if (!outcome.ok) throw new Error(`${mod.name}: ${outcome.reason}`);
          return mod.path;
        }),
      );
      const deletedSymLinkPaths: string[] = [];
      const failures: unknown[] = [];
      for (const result of results) {
        if (result.status === "fulfilled") deletedSymLinkPaths.push(result.value);
        else failures.push(result.reason);
      }
      reportFileOperationFailures("Clean symbolic links in Data", failures);
      // Should be tracked automatically by the data watcher, but chokidar can choke on symlinks here.
      await Promise.all(deletedSymLinkPaths.map((path) => onPackDeleted(path)));
    } catch (error) {
      reportFileOperationFailures("Clean symbolic links in Data", [error]);
    }
  });
  ipcMain.on("saveConfig", (event, payload: ConfigSavePayload) => {
    const { config } = payload;

    applyConfigSavePayloadToAppData(payload);

    const hiddenModNames = new Set(config.hiddenModNames);
    const hiddenAndEnabledCount = appData.enabledMods.filter((mod) => hiddenModNames.has(mod.name)).length;
    mainWindow?.setTitle(
      `WH3 Mod Manager v${version}: ${appData.enabledMods.length} mods enabled` +
        (hiddenAndEnabledCount > 0 ? ` (${hiddenAndEnabledCount} of those hidden)` : "") +
        ` for ${gameToGameName[appData.currentGame]}`,
    );
    writeAppConfig(payload);
  });
  ipcMain.on("getSkillsForSubtype", async (event, subtype: string, subtypeIndex: number, requestId?: string) => {
    // A click should not wait behind stale hover builds. The renderer asks again for any it dropped.
    prefetchSkillsQueue.dropQueued();
    getSkillsForSubtype(subtype, subtypeIndex, requestId).catch((error) =>
      console.log("getSkillsForSubtype failed:", error),
    );
  });
  ipcMain.handle("prefetchSkillsForSubtype", (event, subtype: string, subtypeIndex: number) =>
    prefetchSkillsQueue.request({ subtype, subtypeIndex }),
  );
  // A tree served from the renderer's prefetch cache still has to be remembered for the next rebuild.
  ipcMain.on("setSkillsSelection", (event, subtype: string, subtypeIndex: number) => {
    appData.lastSkillsSelection = {
      currentSubtype: subtype,
      currentSubtypeIndex: subtypeIndex,
    };
  });
  ipcMain.on("createNewSkillTree", async (event, subtype: string) => {
    try {
      const staged = await runSkillsModelCall((handle) =>
        createMainCommands().skillsStageSet({ signature: handle.signature, subtype }),
      );
      if (!staged) return;
      await getSkillsForSubtype(subtype, staged.subtypeIndex);
    } catch (error) {
      console.log("createNewSkillTree failed:", error);
    }
  });
  ipcMain.handle("saveSkillsPack", async (event, data: SaveSkillsPackPayload) => {
    try {
      const dataFolder = appData.gamesToGameFolderPaths[appData.currentGame]?.dataFolder;
      if (!dataFolder) return { success: false, error: "Data folder not found" };
      const ts = data.generationTimestamp || Date.now().toString();
      const {
        subtype,
        subtypeIndex,
        nodes,
        edges,
        packName,
        packDirectory,
        cloneAllSkills,
        tableNameTemplate,
        nodeKeyTemplate,
        skillKeyTemplate,
      } = data;
      const defaultModdersPrefix = normalizeGeneratedPrefix(appData.moddersPrefix);
      const kp = defaultModdersPrefix || "custom";
      const setSuffix = buildDefaultSkillSetSuffix(subtype);
      // One save reads one model: all three queries run in one model call. As before, a query the model
      // rejects (INVALID_ARGS) gives undefined for that query alone, and a lost model gives undefined for
      // it and every later query (the handle is dropped, exactly as a separate call would have found it).
      const savedModelReads = await runSkillsModelCall(async (handle) => {
        let gone = false;
        const read = async (query: Omit<SkillsQueryArgs, "signature">) => {
          if (gone) return undefined;
          try {
            return await querySkills(handle, query);
          } catch (error) {
            if (isSkillsModelGone(error)) {
              gone = true;
              dropGoneSkillsHandle(handle);
              return undefined;
            }
            if (backendErrorCode(error) === "INVALID_ARGS") return undefined;
            throw error;
          }
        };
        return {
          setInfo: await read({ kind: "setInfo", subtype, subtypeIndex }),
          usedKeys: await read({ kind: "usedKeys" }),
          originalSet: await read({ kind: "originalSet", subtype }),
        };
      });
      const currentSetCampaignKey = savedModelReads?.setInfo?.campaignKey || "";
      const usedKeysQuery = savedModelReads?.usedKeys;
      const tn = resolveSkillGenerationTemplate(tableNameTemplate?.trim() || "${prefix}_${setSuffix}_${timestamp}", {
        prefix: kp,
        setSuffix,
        timestamp: ts,
        row: "",
        column: "",
      });
      // Build key mappings: old nodeId → new node key, index-based new skill key
      const nodeIdToNewNodeKey: Record<string, string> = {};
      const nodeIdToNewSkillKey: Record<string, string> = {};
      const usedNodeKeys = new Set<string>(usedKeysQuery?.nodeKeys ?? []);
      // Existing skills that are reused must also reserve their keys so a custom template
      // cannot accidentally generate the same character skill key.
      const usedSkillKeys = new Set<string>([
        ...(usedKeysQuery?.skillKeys ?? []),
        ...nodes.flatMap((node) => (node.existingSkillKey ? [node.existingSkillKey] : [])),
      ]);
      const makeUniqueKey = (baseKey: string, usedKeys: Set<string>) => {
        let key = baseKey;
        let suffix = 2;
        while (usedKeys.has(key)) key = `${baseKey}_${suffix++}`;
        usedKeys.add(key);
        return key;
      };
      for (let i = 0; i < nodes.length; i++) {
        nodeIdToNewNodeKey[nodes[i].nodeId] = makeUniqueKey(
          appendScopedSkillNodeHash(
            resolveSkillGenerationTemplate(nodeKeyTemplate?.trim() || "${prefix}_skill_node_${row}_${column}", {
              prefix: kp,
              setSuffix,
              timestamp: ts,
              row: nodes[i].row.toString(),
              column: nodes[i].column.toString(),
            }),
            currentSetCampaignKey,
            nodes[i].faction,
            nodes[i].subculture,
          ),
          usedNodeKeys,
        );
        if (!cloneAllSkills && nodes[i].existingSkillKey && !nodes[i].cloneSkill) {
          nodeIdToNewSkillKey[nodes[i].nodeId] = nodes[i].existingSkillKey!;
        } else {
          nodeIdToNewSkillKey[nodes[i].nodeId] = makeUniqueKey(
            appendScopedSkillNodeHash(
              resolveSkillGenerationTemplate(skillKeyTemplate?.trim() || "${prefix}_skill_${row}_${column}", {
                prefix: kp,
                setSuffix,
                timestamp: ts,
                row: nodes[i].row.toString(),
                column: nodes[i].column.toString(),
              }),
              currentSetCampaignKey,
              nodes[i].faction,
              nodes[i].subculture,
            ),
            usedSkillKeys,
          );
        }
      }
      const customNodes = cloneAllSkills ? nodes : nodes.filter((n) => !n.existingSkillKey || n.cloneSkill);
      const newSetKey = `${kp}_${setSuffix}`;
      const buildRowFromSchema = (
        dbFields: DBField[],
        values: Record<string, string | boolean>,
      ): (string | boolean)[] => {
        return dbFields.map((field) => {
          if (values[field.name] !== undefined) return values[field.name];
          return field.default_value ?? "";
        });
      };
      const buildDBFileBuffer = async (
        version: number,
        rows: (string | boolean)[][],
        dbFields: DBField[],
      ): Promise<Buffer> => {
        const parts: Buffer[] = [];
        // Version marker
        parts.push(Buffer.from([0xfc, 0xfd, 0xfe, 0xff]));
        // Version number (int32 LE)
        const vBuf = Buffer.alloc(4);
        vBuf.writeInt32LE(version, 0);
        parts.push(vBuf);
        // Marker byte
        parts.push(Buffer.from([0x01]));
        // Entry count (int32 LE)
        const cBuf = Buffer.alloc(4);
        cBuf.writeInt32LE(rows.length, 0);
        parts.push(cBuf);
        // Row data
        for (const row of rows) {
          for (let i = 0; i < dbFields.length; i++) {
            parts.push(await typeToBuffer(dbFields[i].field_type, row[i]));
          }
        }
        return Buffer.concat(parts);
      };
      const buildLocFileBuffer = async (rows: (string | boolean)[][]): Promise<Buffer> => {
        const parts: Buffer[] = [];
        parts.push(Buffer.from([0xff, 0xfe])); // BOM
        parts.push(Buffer.from([0x4c, 0x4f, 0x43])); // "LOC"
        parts.push(Buffer.from([0x00])); // marker
        const cBuf = Buffer.alloc(4);
        cBuf.writeInt32LE(1, 0);
        parts.push(cBuf);
        cBuf.writeInt32LE(rows.length, 0);
        parts.push(cBuf);
        for (const row of rows) {
          for (let i = 0; i < LocFields.length; i++) {
            parts.push(await typeToBuffer(LocFields[i].field_type, row[i]));
          }
        }
        return Buffer.concat(parts);
      };
      const defaultTableVersions = await getDefaultTableVersionsForGame(appData.currentGame);
      const getPreferredSchema = (tableName: string) => {
        const versions = DBNameToDBVersions[appData.currentGame][tableName];
        if (!versions || versions.length === 0) throw new Error(`No schema found for ${tableName}`);
        const defaultVersion = defaultTableVersions?.[tableName];
        return versions.find((version) => version.version === defaultVersion) || versions[0];
      };
      const packFiles: NewPackedFile[] = [];
      // 1. character_skill_node_sets_tables — one row
      {
        const tableName = "character_skill_node_sets_tables";
        const schema = getPreferredSchema(tableName);
        const originalSet = savedModelReads?.originalSet?.originalSet;
        const rows = [
          buildRowFromSchema(schema.fields, {
            key: newSetKey,
            agent_subtype_key: subtype,
            agent_key: originalSet?.agentKey || "",
            campaign_key: originalSet?.campaignKey || "",
            faction_key: originalSet?.factionKey || "",
            subculture: originalSet?.subculture || "",
            for_army: originalSet?.forArmy || "false",
            for_navy: originalSet?.forNavy || "false",
          }),
        ];
        const buffer = await buildDBFileBuffer(schema.version, rows, schema.fields);
        packFiles.push({ name: `db\\${tableName}\\${tn}`, file_size: buffer.length, buffer });
      }
      // 2. character_skills_tables — one row per custom node (existing skills already exist)
      {
        const tableName = "character_skills_tables";
        const schema = getPreferredSchema(tableName);
        const rows = customNodes.map((node, i) =>
          buildRowFromSchema(schema.fields, {
            key: nodeIdToNewSkillKey[node.nodeId],
            image_path: normalizeSkillIconPath(node.imgPath || ""),
            unlocked_at_rank: (node.unlockRank ?? 0).toString(),
          }),
        );
        if (rows.length > 0) {
          const buffer = await buildDBFileBuffer(schema.version, rows, schema.fields);
          packFiles.push({ name: `db\\${tableName}\\${tn}`, file_size: buffer.length, buffer });
        }
      }
      // 3. character_skill_nodes_tables — one row per node
      {
        const tableName = "character_skill_nodes_tables";
        const schema = getPreferredSchema(tableName);
        const rows = nodes.map((node, i) =>
          buildRowFromSchema(schema.fields, {
            key: nodeIdToNewNodeKey[node.nodeId],
            character_skill_key: nodeIdToNewSkillKey[node.nodeId],
            tier: node.column.toString(),
            indent: node.row.toString(),
            visible_in_ui: node.visibleInUI === false ? "0" : "1",
            faction_key: node.faction || "",
            subculture: node.subculture || "",
            required_num_parents: (node.requiredNumParents || 0).toString(),
          }),
        );
        const buffer = await buildDBFileBuffer(schema.version, rows, schema.fields);
        packFiles.push({ name: `db\\${tableName}\\${tn}`, file_size: buffer.length, buffer });
      }
      // 4. character_skill_node_set_items_tables — one row per node
      {
        const tableName = "character_skill_node_set_items_tables";
        const schema = getPreferredSchema(tableName);
        const rows = nodes.map((node) =>
          buildRowFromSchema(schema.fields, {
            set: newSetKey,
            item: nodeIdToNewNodeKey[node.nodeId],
            mod_disabled: "false",
          }),
        );
        const buffer = await buildDBFileBuffer(schema.version, rows, schema.fields);
        packFiles.push({ name: `db\\${tableName}\\${tn}`, file_size: buffer.length, buffer });
      }
      // 5. character_skill_node_links_tables — one row per edge
      if (edges.length > 0) {
        const tableName = "character_skill_node_links_tables";
        const schema = getPreferredSchema(tableName);
        const rows = edges
          .filter((e) => nodeIdToNewNodeKey[e.source] && nodeIdToNewNodeKey[e.target])
          .map((edge) =>
            buildRowFromSchema(schema.fields, {
              parent_key: nodeIdToNewNodeKey[edge.source],
              child_key: nodeIdToNewNodeKey[edge.target],
              link_type: edge.linkType || "REQUIRED",
              parent_link_position: edge.parentLinkPosition || "1",
              child_link_position: edge.childLinkPosition || "1",
              parent_link_position_offset: edge.parentLinkPositionOffset || "0",
              child_link_position_offset: edge.childLinkPositionOffset || "0",
            }),
          );
        if (rows.length > 0) {
          const buffer = await buildDBFileBuffer(schema.version, rows, schema.fields);
          packFiles.push({ name: `db\\${tableName}\\${tn}`, file_size: buffer.length, buffer });
        }
      }
      // 6. character_skill_level_to_effects_junctions_tables — one row per effect per custom skill (existing skills already have effects)
      {
        const tableName = "character_skill_level_to_effects_junctions_tables";
        const schema = getPreferredSchema(tableName);
        const rows: (string | boolean)[][] = [];
        for (const node of customNodes) {
          const skillKey = nodeIdToNewSkillKey[node.nodeId];
          for (const effect of node.effects || []) {
            rows.push(
              buildRowFromSchema(schema.fields, {
                character_skill_key: skillKey,
                effect_key: effect.effectKey,
                effect_scope: effect.effectScope || "character_to_character_own",
                level: (effect.level || 1).toString(),
                value: effect.value || "0",
              }),
            );
          }
        }
        if (rows.length > 0) {
          const buffer = await buildDBFileBuffer(schema.version, rows, schema.fields);
          packFiles.push({ name: `db\\${tableName}\\${tn}`, file_size: buffer.length, buffer });
        }
      }
      // 7. character_skill_nodes_skill_locks_tables — one row per skill lock
      if (data.skillLocks && data.skillLocks.length > 0) {
        const tableName = "character_skill_nodes_skill_locks_tables";
        const schema = getPreferredSchema(tableName);
        const rows = data.skillLocks
          .filter((lock) => nodes.some((n) => n.nodeId === lock.lockedNodeId))
          .map((lock) => {
            const lockingNode = nodes.find(
              (n) =>
                n.skillId === lock.lockingSkillKey ||
                n.existingSkillKey === lock.lockingSkillKey ||
                n.nodeId === lock.lockingSkillKey,
            );
            return buildRowFromSchema(schema.fields, {
              character_skill: lockingNode
                ? nodeIdToNewSkillKey[lockingNode.nodeId] || lock.lockingSkillKey
                : lock.lockingSkillKey,
              character_skill_node: nodeIdToNewNodeKey[lock.lockedNodeId] || lock.lockedNodeId,
              level: lock.requiredLevel.toString(),
            });
          });
        if (rows.length > 0) {
          const buffer = await buildDBFileBuffer(schema.version, rows, schema.fields);
          packFiles.push({ name: `db\\${tableName}\\${tn}`, file_size: buffer.length, buffer });
        }
      }
      // 8. Loc file — name and description for each custom skill
      {
        const rows: (string | boolean)[][] = [];
        for (const node of customNodes) {
          const skillKey = nodeIdToNewSkillKey[node.nodeId];
          rows.push([`character_skills_localised_name_${skillKey}`, node.label, false]);
          rows.push([`character_skills_localised_description_${skillKey}`, node.description, false]);
        }
        if (rows.length > 0) {
          const buffer = await buildLocFileBuffer(rows);
          packFiles.push({ name: `text\\db\\${tn}.loc`, file_size: buffer.length, buffer });
        }
      }
      const finalPackName = packName.endsWith(".pack") ? packName : `${packName}.pack`;
      const packPath = nodePath.join(packDirectory || dataFolder, finalPackName);
      console.log(
        `Writing skills pack to ${packPath} with ${packFiles.length} tables (including ${data.skillLocks?.length || 0} skill locks)`,
      );
      for (const pf of packFiles) {
        console.log(`  ${pf.name}: ${pf.file_size} bytes`);
      }
      await writeGeneratedPack(packFiles, packPath);
      console.log("Skills pack written successfully");
      return { success: true, packPath, packName: finalPackName };
    } catch (err: any) {
      console.error("Failed to save skills pack:", err);
      return { success: false, error: err.message || String(err) };
    }
  });
  ipcMain.handle("saveSkillsChanges", async (event, data: SaveSkillsChangesPayload) => {
    try {
      const dataFolder = appData.gamesToGameFolderPaths[appData.currentGame]?.dataFolder;
      if (!dataFolder) return { success: false, error: "Data folder not found" };
      const ts = data.generationTimestamp || Date.now().toString();
      const {
        subtype,
        subtypeIndex,
        overrideNodes,
        replacedNodes,
        newNodes,
        deletedNodeKeys,
        edges,
        packName,
        packDirectory,
        tableNameTemplate,
      } = data;
      const defaultModdersPrefix = normalizeGeneratedPrefix(appData.moddersPrefix);
      const kp = defaultModdersPrefix || "custom";
      const setSuffix = buildDefaultSkillSetSuffix(subtype);
      const tn = resolveSkillGenerationTemplate(tableNameTemplate?.trim() || "${prefix}_${setSuffix}_${timestamp}", {
        prefix: kp,
        setSuffix,
        timestamp: ts,
        row: "",
        column: "",
      });
      // Get original set key
      const subtypeSets = (await runSkillsModelCall((handle) => querySkills(handle, { kind: "subtypeSets", subtype })))
        ?.sets;
      if (!subtypeSets || !subtypeSets[subtypeIndex]) {
        return { success: false, error: `No skill set found for ${subtype} index ${subtypeIndex}` };
      }
      const originalSetKey = subtypeSets[subtypeIndex];
      const buildRowFromSchema = (
        dbFields: DBField[],
        values: Record<string, string | boolean>,
      ): (string | boolean)[] => {
        return dbFields.map((field) => {
          if (values[field.name] !== undefined) return values[field.name];
          return field.default_value ?? "";
        });
      };
      const buildDBFileBuffer = async (
        version: number,
        rows: (string | boolean)[][],
        dbFields: DBField[],
      ): Promise<Buffer> => {
        const parts: Buffer[] = [];
        parts.push(Buffer.from([0xfc, 0xfd, 0xfe, 0xff]));
        const vBuf = Buffer.alloc(4);
        vBuf.writeInt32LE(version, 0);
        parts.push(vBuf);
        parts.push(Buffer.from([0x01]));
        const cBuf = Buffer.alloc(4);
        cBuf.writeInt32LE(rows.length, 0);
        parts.push(cBuf);
        for (const row of rows) {
          for (let i = 0; i < dbFields.length; i++) {
            parts.push(await typeToBuffer(dbFields[i].field_type, row[i]));
          }
        }
        return Buffer.concat(parts);
      };
      const buildLocFileBuffer = async (rows: (string | boolean)[][]): Promise<Buffer> => {
        const parts: Buffer[] = [];
        parts.push(Buffer.from([0xff, 0xfe]));
        parts.push(Buffer.from([0x4c, 0x4f, 0x43]));
        parts.push(Buffer.from([0x00]));
        const cBuf = Buffer.alloc(4);
        cBuf.writeInt32LE(1, 0);
        parts.push(cBuf);
        cBuf.writeInt32LE(rows.length, 0);
        parts.push(cBuf);
        for (const row of rows) {
          for (let i = 0; i < LocFields.length; i++) {
            parts.push(await typeToBuffer(LocFields[i].field_type, row[i]));
          }
        }
        return Buffer.concat(parts);
      };
      const defaultTableVersions = await getDefaultTableVersionsForGame(appData.currentGame);
      const getPreferredSchema = (tableName: string) => {
        const versions = DBNameToDBVersions[appData.currentGame][tableName];
        if (!versions || versions.length === 0) throw new Error(`No schema found for ${tableName}`);
        const defaultVersion = defaultTableVersions?.[tableName];
        return versions.find((version) => version.version === defaultVersion) || versions[0];
      };
      const packFiles: NewPackedFile[] = [];
      // 1. character_skill_nodes_tables — override nodes (same key) + replacement/new nodes (new keys)
      {
        const tableName = "character_skill_nodes_tables";
        const schema = getPreferredSchema(tableName);
        const rows: (string | boolean)[][] = [];
        for (const node of overrideNodes) {
          rows.push(
            buildRowFromSchema(schema.fields, {
              key: node.originalNodeKey,
              character_skill_key: node.characterSkillKey,
              tier: node.tier.toString(),
              indent: node.indent.toString(),
              visible_in_ui: node.visibleInUI === false ? "0" : "1",
              faction_key: node.faction || "",
              subculture: node.subculture || "",
              required_num_parents: (node.requiredNumParents || 0).toString(),
            }),
          );
        }
        for (const node of replacedNodes) {
          rows.push(
            buildRowFromSchema(schema.fields, {
              key: node.newNodeKey,
              character_skill_key: node.newSkillKey || node.characterSkillKey,
              tier: node.tier.toString(),
              indent: node.indent.toString(),
              visible_in_ui: node.visibleInUI === false ? "0" : "1",
              faction_key: node.faction || "",
              subculture: node.subculture || "",
              required_num_parents: (node.requiredNumParents || 0).toString(),
            }),
          );
        }
        for (const node of newNodes) {
          rows.push(
            buildRowFromSchema(schema.fields, {
              key: node.newNodeKey,
              character_skill_key: node.newSkillKey,
              tier: node.tier.toString(),
              indent: node.indent.toString(),
              visible_in_ui: node.visibleInUI === false ? "0" : "1",
              faction_key: node.faction || "",
              subculture: node.subculture || "",
              required_num_parents: (node.requiredNumParents || 0).toString(),
            }),
          );
        }
        if (rows.length > 0) {
          const buffer = await buildDBFileBuffer(schema.version, rows, schema.fields);
          packFiles.push({ name: `db\\${tableName}\\${tn}`, file_size: buffer.length, buffer });
        }
      }
      // 2. character_skill_node_set_items_tables — disable replaced/deleted originals, add replacement/new nodes
      {
        const tableName = "character_skill_node_set_items_tables";
        const schema = getPreferredSchema(tableName);
        const rows: (string | boolean)[][] = [];
        // Disable original nodes that are being replaced
        for (const node of replacedNodes) {
          rows.push(
            buildRowFromSchema(schema.fields, {
              set: originalSetKey,
              item: node.originalNodeKey,
              mod_disabled: "true",
            }),
          );
        }
        // Disable deleted nodes
        for (const nodeKey of deletedNodeKeys) {
          rows.push(
            buildRowFromSchema(schema.fields, {
              set: originalSetKey,
              item: nodeKey,
              mod_disabled: "true",
            }),
          );
        }
        // Add replacement nodes to set
        for (const node of replacedNodes) {
          rows.push(
            buildRowFromSchema(schema.fields, {
              set: originalSetKey,
              item: node.newNodeKey,
              mod_disabled: "false",
            }),
          );
        }
        // Add new nodes to set
        for (const node of newNodes) {
          rows.push(
            buildRowFromSchema(schema.fields, {
              set: originalSetKey,
              item: node.newNodeKey,
              mod_disabled: "false",
            }),
          );
        }
        if (rows.length > 0) {
          const buffer = await buildDBFileBuffer(schema.version, rows, schema.fields);
          packFiles.push({ name: `db\\${tableName}\\${tn}`, file_size: buffer.length, buffer });
        }
      }
      // 3. character_skill_node_links_tables — edges for replaced/new nodes
      if (edges.length > 0) {
        const tableName = "character_skill_node_links_tables";
        const schema = getPreferredSchema(tableName);
        const rows = edges.map((edge) =>
          buildRowFromSchema(schema.fields, {
            parent_key: edge.parentKey,
            child_key: edge.childKey,
            link_type: edge.linkType || "REQUIRED",
            parent_link_position: edge.parentLinkPosition || "1",
            child_link_position: edge.childLinkPosition || "1",
            parent_link_position_offset: edge.parentLinkPositionOffset || "0",
            child_link_position_offset: edge.childLinkPositionOffset || "0",
          }),
        );
        if (rows.length > 0) {
          const buffer = await buildDBFileBuffer(schema.version, rows, schema.fields);
          packFiles.push({ name: `db\\${tableName}\\${tn}`, file_size: buffer.length, buffer });
        }
      }
      // 4. character_skills_tables — new custom skills plus cloned/edited skills on replaced nodes.
      // A replacement gets a new node key because the node-set item table has no delete/update
      // operation for the old composite-key rows; metadata changes likewise need a new skill key
      // so the original character skill remains untouched.
      const customSkillNodes = [
        ...newNodes.filter((n) => n.shouldCreateCharacterSkill),
        ...replacedNodes.filter(
          (n) =>
            !!n.newSkillKey &&
            n.label !== undefined &&
            n.description !== undefined &&
            n.imgPath !== undefined &&
            n.unlockRank !== undefined &&
            n.effects !== undefined &&
            n.maxLevel !== undefined,
        ),
      ];
      if (customSkillNodes.length > 0) {
        const tableName = "character_skills_tables";
        const schema = getPreferredSchema(tableName);
        const rows = customSkillNodes.map((node) =>
          buildRowFromSchema(schema.fields, {
            key: node.newSkillKey!,
            image_path: normalizeSkillIconPath(node.imgPath || ""),
            unlocked_at_rank: (node.unlockRank ?? 0).toString(),
          }),
        );
        if (rows.length > 0) {
          const buffer = await buildDBFileBuffer(schema.version, rows, schema.fields);
          packFiles.push({ name: `db\\${tableName}\\${tn}`, file_size: buffer.length, buffer });
        }
      }
      // 5. character_skill_level_to_effects_junctions_tables — effects for new custom skills
      {
        const tableName = "character_skill_level_to_effects_junctions_tables";
        const schema = getPreferredSchema(tableName);
        const rows: (string | boolean)[][] = [];
        for (const node of customSkillNodes) {
          for (const effect of node.effects || []) {
            rows.push(
              buildRowFromSchema(schema.fields, {
                character_skill_key: node.newSkillKey!,
                effect_key: effect.effectKey,
                effect_scope: effect.effectScope || "character_to_character_own",
                level: (effect.level || 1).toString(),
                value: effect.value || "0",
              }),
            );
          }
        }
        if (rows.length > 0) {
          const buffer = await buildDBFileBuffer(schema.version, rows, schema.fields);
          packFiles.push({ name: `db\\${tableName}\\${tn}`, file_size: buffer.length, buffer });
        }
      }
      // 6. character_skill_nodes_skill_locks_tables
      if (data.skillLocks && data.skillLocks.length > 0) {
        const tableName = "character_skill_nodes_skill_locks_tables";
        const schema = getPreferredSchema(tableName);
        const rows = data.skillLocks.map((lock) =>
          buildRowFromSchema(schema.fields, {
            character_skill: lock.lockingSkillKey,
            character_skill_node: lock.lockedNodeKey,
            level: lock.requiredLevel.toString(),
          }),
        );
        if (rows.length > 0) {
          const buffer = await buildDBFileBuffer(schema.version, rows, schema.fields);
          packFiles.push({ name: `db\\${tableName}\\${tn}`, file_size: buffer.length, buffer });
        }
      }
      // 7. Loc file — name and description for new custom skills
      {
        const rows: (string | boolean)[][] = [];
        for (const node of customSkillNodes) {
          rows.push([`character_skills_localised_name_${node.newSkillKey!}`, node.label || "", false]);
          rows.push([`character_skills_localised_description_${node.newSkillKey!}`, node.description || "", false]);
        }
        if (rows.length > 0) {
          const buffer = await buildLocFileBuffer(rows);
          packFiles.push({ name: `text\\db\\${tn}.loc`, file_size: buffer.length, buffer });
        }
      }
      if (packFiles.length === 0) {
        return { success: false, error: "No changes detected" };
      }
      const finalPackName = packName.endsWith(".pack") ? packName : `${packName}.pack`;
      const packPath = nodePath.join(packDirectory || dataFolder, finalPackName);
      console.log(`Writing changes pack to ${packPath} with ${packFiles.length} tables`);
      for (const pf of packFiles) {
        console.log(`  ${pf.name}: ${pf.file_size} bytes`);
      }
      await writeGeneratedPack(packFiles, packPath);
      console.log("Changes pack written successfully");
      return { success: true, packPath, packName: finalPackName };
    } catch (err: any) {
      console.error("Failed to save changes pack:", err);
      return { success: false, error: err.message || String(err) };
    }
  });
  /** The three technology reads answer the backend's JSON text, which the preload parses (main never parses it). */
  ipcMain.handle("getTechnologyNodeSets", async (): Promise<string> => {
    return (
      (await runTechnologyCall((handle) =>
        getMainBackend().command("tech_node_sets", JSON.stringify({ signature: handle.signature }), null),
      )) ?? "[]"
    );
  });
  ipcMain.handle("getTechnologyTree", async (event, setKey: string): Promise<string | undefined> => {
    return runTechnologyCall((handle) =>
      getMainBackend().command(
        "tech_tree",
        JSON.stringify({ signature: handle.signature, setKey, iconGeneration: handle.iconGeneration }),
        null,
      ),
    );
  });
  /** Identifies the model the tree and catalog requests are answered from; the renderer keys its catalog cache by it. */
  ipcMain.handle("getTechnologyModelKey", async (): Promise<string | undefined> => {
    return runTechnologyCall(async (handle) => `${handle.signature}:${handle.iconGeneration}`);
  });
  /** The set-independent lists (technologies, technology icons, effects); the renderer fetches them once per model. */
  ipcMain.handle("getTechnologyCatalog", async (): Promise<string | undefined> => {
    return runTechnologyCall((handle) =>
      getMainBackend().command(
        "tech_catalog",
        JSON.stringify({ signature: handle.signature, iconGeneration: handle.iconGeneration }),
        null,
      ),
    );
  });
  ipcMain.handle("saveTechnologyPack", async (event, data: SaveTechnologyPackPayload) => {
    try {
      const dataFolder = appData.gamesToGameFolderPaths[appData.currentGame]?.dataFolder;
      if (!dataFolder) return { success: false, error: "Data folder not found" };
      const technologyData = await getTechnologySaveView();
      if (!technologyData) return { success: false, error: "Technology data could not be loaded" };
      if (!data.packName?.trim()) return { success: false, error: "Pack name is required" };
      const defaultModdersPrefix = normalizeGeneratedPrefix(appData.moddersPrefix);
      const generationPrefix = defaultModdersPrefix || "custom";
      const resolveGenerationTemplate = (
        template: string,
        variables: { prefix: string; nodeSet: string; row: string; column: string; timestamp?: string },
      ) =>
        template
          .replaceAll("${prefix}", variables.prefix)
          .replaceAll("${xxx}", variables.prefix)
          .replaceAll("${nodeSet}", variables.nodeSet)
          .replaceAll("${yyy}", variables.nodeSet)
          .replaceAll("${timestamp}", variables.timestamp ?? "")
          .replaceAll("${row}", variables.row)
          .replaceAll("${r}", variables.row)
          .replaceAll("${column}", variables.column)
          .replaceAll("${c}", variables.column);
      const generationTimestamp = Date.now().toString();
      const targetSetKey = data.technologyNodeSetOverride?.trim()
        ? resolveGenerationTemplate(data.technologyNodeSetOverride.trim(), {
            prefix: generationPrefix,
            nodeSet: data.setKey,
            row: "",
            column: "",
            timestamp: generationTimestamp,
          })
        : data.setKey;
      if (!targetSetKey.trim()) return { success: false, error: "Technology node set is required" };
      const shouldCloneNodeSet = targetSetKey !== data.setKey;
      const sourceSetExists = !!technologyData.setsByKey[data.setKey];
      const shouldWriteNodeSet = shouldCloneNodeSet || !sourceSetExists;
      const shouldCloneTechnologies = !!data.cloneTechnologies;
      const usedTechnologyUniqueIndexes = technologyData.usedUniqueIndexes;
      const finalPackName = data.packName.endsWith(".pack") ? data.packName : `${data.packName}.pack`;
      const packPath = nodePath.join(data.packDirectory || dataFolder, finalPackName);
      const nodeKeyTemplate = data.nodeKeyTemplate?.trim() || "${prefix}_tech_node_${nodeSet}_${row}_${column}";
      const technologyKeyTemplate = data.technologyKeyTemplate?.trim() || "${prefix}_tech_${nodeSet}_${row}_${column}";
      const buildRowFromSchema = (
        dbFields: DBField[],
        values: Record<string, string | boolean>,
      ): (string | boolean)[] => {
        return dbFields.map((field) => {
          if (values[field.name] !== undefined) return values[field.name];
          return field.default_value ?? "";
        });
      };
      const buildDBFileBuffer = async (
        version: number,
        rows: (string | boolean)[][],
        dbFields: DBField[],
      ): Promise<Buffer> => {
        const parts: Buffer[] = [];
        parts.push(Buffer.from([0xfc, 0xfd, 0xfe, 0xff]));
        const versionBuffer = Buffer.alloc(4);
        versionBuffer.writeInt32LE(version, 0);
        parts.push(versionBuffer);
        parts.push(Buffer.from([0x01]));
        const countBuffer = Buffer.alloc(4);
        countBuffer.writeInt32LE(rows.length, 0);
        parts.push(countBuffer);
        for (const row of rows) {
          for (let i = 0; i < dbFields.length; i++) {
            parts.push(await typeToBuffer(dbFields[i].field_type, row[i]));
          }
        }
        return Buffer.concat(parts);
      };
      const buildLocFileBuffer = async (rows: (string | boolean)[][]): Promise<Buffer> => {
        const parts: Buffer[] = [];
        parts.push(Buffer.from([0xff, 0xfe]));
        parts.push(Buffer.from([0x4c, 0x4f, 0x43]));
        parts.push(Buffer.from([0x00]));
        const cBuf = Buffer.alloc(4);
        cBuf.writeInt32LE(1, 0);
        parts.push(cBuf);
        cBuf.writeInt32LE(rows.length, 0);
        parts.push(cBuf);
        for (const row of rows) {
          for (let i = 0; i < LocFields.length; i++) {
            parts.push(await typeToBuffer(LocFields[i].field_type, row[i]));
          }
        }
        return Buffer.concat(parts);
      };
      const defaultTableVersions = await getDefaultTableVersionsForGame(appData.currentGame);
      const getPreferredSchema = (tableNameToResolve: string) => {
        const versions = DBNameToDBVersions[appData.currentGame][tableNameToResolve];
        if (!versions || versions.length === 0) throw new Error(`No schema found for ${tableNameToResolve}`);
        const defaultVersion = defaultTableVersions?.[tableNameToResolve];
        return versions.find((version) => version.version === defaultVersion) || versions[0];
      };
      const tableName = resolveGenerationTemplate(
        data.tableNameOverride?.trim() || "${prefix}_${nodeSet}_${timestamp}",
        {
          prefix: generationPrefix,
          nodeSet: targetSetKey,
          row: "",
          column: "",
          timestamp: generationTimestamp,
        },
      );
      const packFiles: NewPackedFile[] = [];
      const dedupedNodesByNodeKey = new Map<string, SaveTechnologyPackPayload["nodes"][number]>();
      for (const node of data.nodes) {
        if (node.setKey !== data.setKey) continue;
        dedupedNodesByNodeKey.set(node.nodeKey, node);
      }
      const sourceNodes = [...dedupedNodesByNodeKey.values()];
      if (sourceNodes.length < 1) return { success: false, error: "No technology nodes provided" };

      const nodeKeyRemap = new Map<string, string>();
      const remappedNodes = sourceNodes.map((sourceNode) => {
        const templateVariables = {
          prefix: generationPrefix,
          nodeSet: targetSetKey,
          row: sourceNode.indent.toString(),
          column: sourceNode.tier.toString(),
        };
        const generatedNodeKey = resolveGenerationTemplate(nodeKeyTemplate, templateVariables);
        const generatedTechnologyKey = resolveGenerationTemplate(technologyKeyTemplate, templateVariables);
        const finalNode = {
          ...sourceNode,
          nodeKey: shouldCloneNodeSet
            ? appendScopedTechNodeHash(generatedNodeKey, sourceNode.campaignKey, sourceNode.factionKey)
            : sourceNode.nodeKey,
          technologyKey: shouldCloneTechnologies
            ? appendScopedTechNodeHash(generatedTechnologyKey, sourceNode.campaignKey, sourceNode.factionKey)
            : sourceNode.technologyKey,
          setKey: targetSetKey,
        };
        nodeKeyRemap.set(sourceNode.nodeKey, finalNode.nodeKey);
        return { sourceNode, finalNode };
      });

      const seenNodeKeys = new Set<string>();
      const seenTechnologyKeys = new Set<string>();
      const newTechnologyDefinitionByKey = new Map<string, string>();
      for (const { finalNode } of remappedNodes) {
        if (seenNodeKeys.has(finalNode.nodeKey)) {
          return {
            success: false,
            error: `Generated duplicate technology node key: ${finalNode.nodeKey}`,
          };
        }
        seenNodeKeys.add(finalNode.nodeKey);
        if (shouldCloneNodeSet && technologyData.nodesByKey[finalNode.nodeKey]) {
          return {
            success: false,
            error: `Generated technology node key already exists: ${finalNode.nodeKey}`,
          };
        }
        if (shouldCloneTechnologies) {
          if (seenTechnologyKeys.has(finalNode.technologyKey)) {
            return {
              success: false,
              error: `Generated duplicate technology key: ${finalNode.technologyKey}`,
            };
          }
          seenTechnologyKeys.add(finalNode.technologyKey);
          if (technologyData.technologyRowsByKey[finalNode.technologyKey]) {
            return {
              success: false,
              error: `Generated technology key already exists: ${finalNode.technologyKey}`,
            };
          }
        }
        if (!technologyData.technologyRowsByKey[finalNode.technologyKey]) {
          const definition = JSON.stringify({
            displayName: finalNode.displayName || finalNode.technologyKey,
            shortDescription: finalNode.shortDescription ?? "",
            longDescription: finalNode.longDescription ?? "",
            researchPointsRequired: finalNode.researchPointsRequired,
            iconPath: finalNode.iconPath ?? "",
            isHidden: !!finalNode.isHidden,
            buildingLevel: finalNode.buildingLevel ?? "",
            effects: (finalNode.effects || [])
              .map((effect) => ({ effectKey: effect.effectKey, value: effect.value || "" }))
              .sort((left, right) =>
                left.effectKey === right.effectKey
                  ? left.value.localeCompare(right.value)
                  : left.effectKey.localeCompare(right.effectKey),
              ),
          });
          const existingDefinition = newTechnologyDefinitionByKey.get(finalNode.technologyKey);
          if (existingDefinition && existingDefinition !== definition) {
            return {
              success: false,
              error: `Duplicate custom technology key has conflicting definitions: ${finalNode.technologyKey}`,
            };
          }
          newTechnologyDefinitionByKey.set(finalNode.technologyKey, definition);
        }
      }

      const finalNodes = remappedNodes.map(({ finalNode }) => finalNode);
      const normalizeUiTabMappings = (mappings: Record<string, string[]>) =>
        JSON.stringify(
          Object.fromEntries(
            Object.entries(mappings)
              .map(([tabKey, nodeKeys]) => [tabKey, [...new Set(nodeKeys)].sort()] as const)
              .sort(([left], [right]) => left.localeCompare(right)),
          ),
        );
      const uiTabMappingsChanged =
        normalizeUiTabMappings(data.uiTabToNodes || {}) !== normalizeUiTabMappings(technologyData.uiTabToNodes);
      const shouldWriteNodeMappings =
        shouldCloneNodeSet ||
        remappedNodes.some(({ sourceNode, finalNode }) => sourceNode.nodeKey !== finalNode.nodeKey) ||
        Object.values(data.uiTabToNodes || {}).some((nodeKeys) =>
          nodeKeys.some((nodeKey) => !technologyData.nodesByKey[nodeKey]),
        ) ||
        uiTabMappingsChanged;
      const referencedUiGroupKeys = new Set(
        finalNodes
          .map((node) => node.optionalUiGroup)
          .filter((groupKey): groupKey is string => !!groupKey && groupKey.trim() !== ""),
      );
      if (shouldWriteNodeMappings) {
        for (const bounds of data.uiGroupBounds || []) {
          referencedUiGroupKeys.add(bounds.groupKey);
        }
      }
      const uiGroupKeyRemap = new Map<string, string>();
      [...referencedUiGroupKeys]
        .sort((left, right) => collator.compare(left, right))
        .forEach((groupKey, index) => {
          uiGroupKeyRemap.set(
            groupKey,
            shouldCloneNodeSet ? `${generationPrefix}_${targetSetKey}_${index + 1}` : groupKey,
          );
        });

      if (shouldWriteNodeSet) {
        const setSchema = getPreferredSchema("technology_node_sets_tables");
        const originalSetRow = technologyData.setRowsByKey[data.setKey] || {};
        const originalSet = technologyData.setsByKey[data.setKey];
        const setRows = [
          buildRowFromSchema(setSchema.fields, {
            ...originalSetRow,
            key: targetSetKey,
            campaign_key: originalSet?.campaignKey || "",
            faction_key: originalSet?.factionKey || "",
            culture: originalSet?.culture || "",
            subculture: originalSet?.subculture || "",
            technology_category: originalSet?.technologyCategory || "",
            localised_name: originalSet?.localizedName || "",
            localized_name: originalSet?.localizedName || "",
            tooltip_string: originalSet?.tooltipString || "",
          }),
        ];
        const buffer = await buildDBFileBuffer(setSchema.version, setRows, setSchema.fields);
        packFiles.push({
          name: `db\\technology_node_sets_tables\\${tableName}`,
          file_size: buffer.length,
          buffer,
        });
      }

      const nodeSchema = getPreferredSchema("technology_nodes_tables");
      const nodeRows = remappedNodes.map(({ sourceNode, finalNode }) =>
        buildRowFromSchema(nodeSchema.fields, {
          ...(technologyData.nodeRowsByKey[sourceNode.nodeKey] || {}),
          key: finalNode.nodeKey,
          technology_key: finalNode.technologyKey,
          technology_node_set: targetSetKey,
          tier: finalNode.tier.toString(),
          indent: finalNode.indent.toString(),
          required_parents: finalNode.requiredParents.toString(),
          campaign_key: finalNode.campaignKey || "",
          faction_key: finalNode.factionKey || "",
          pixel_offset_x: finalNode.pixelOffsetX.toString(),
          pixel_offset_y: finalNode.pixelOffsetY.toString(),
          research_points_required: finalNode.researchPointsRequired.toString(),
          optional_ui_group: finalNode.optionalUiGroup ? (uiGroupKeyRemap.get(finalNode.optionalUiGroup) ?? "") : "",
        }),
      );
      if (nodeRows.length > 0) {
        const buffer = await buildDBFileBuffer(nodeSchema.version, nodeRows, nodeSchema.fields);
        packFiles.push({
          name: `db\\technology_nodes_tables\\${tableName}`,
          file_size: buffer.length,
          buffer,
        });
      }
      if (referencedUiGroupKeys.size > 0) {
        const uiGroupsSchema = getPreferredSchema("technology_ui_groups_tables");
        const uiGroupRows = [...referencedUiGroupKeys]
          .map((groupKey) => {
            const group = technologyData.uiGroupsByKey[groupKey];
            if (!group) return undefined;
            return buildRowFromSchema(uiGroupsSchema.fields, {
              key: uiGroupKeyRemap.get(group.key) || group.key,
              colour_red: group.colourRed.toString(),
              colour_green: group.colourGreen.toString(),
              colour_blue: group.colourBlue.toString(),
              colour_hex: group.colourHex,
              optional_background_image: group.optionalBackgroundImage || "",
              optional_display_name: group.optionalDisplayName || "",
              optional_display_desctiption: group.optionalDisplayDescription || "",
              optional_display_description: group.optionalDisplayDescription || "",
            });
          })
          .filter((row): row is (string | boolean)[] => !!row);
        if (uiGroupRows.length > 0) {
          const buffer = await buildDBFileBuffer(uiGroupsSchema.version, uiGroupRows, uiGroupsSchema.fields);
          packFiles.push({
            name: `db\\technology_ui_groups_tables\\${tableName}`,
            file_size: buffer.length,
            buffer,
          });
        }
      }

      if (shouldWriteNodeMappings) {
        const uiTabsToNodesSchema = getPreferredSchema("technology_ui_tabs_to_technology_nodes_junctions_tables");
        const uiTabsToNodesRows = Object.entries(data.uiTabToNodes || {}).flatMap(([tab, nodeKeys]) =>
          nodeKeys
            .map((nodeKey) => nodeKeyRemap.get(nodeKey))
            .filter((nodeKey): nodeKey is string => !!nodeKey)
            .map((nodeKey) =>
              buildRowFromSchema(uiTabsToNodesSchema.fields, {
                tab,
                node: nodeKey,
              }),
            ),
        );
        if (uiTabsToNodesRows.length > 0) {
          const buffer = await buildDBFileBuffer(
            uiTabsToNodesSchema.version,
            uiTabsToNodesRows,
            uiTabsToNodesSchema.fields,
          );
          packFiles.push({
            name: `db\\technology_ui_tabs_to_technology_nodes_junctions_tables\\${tableName}`,
            file_size: buffer.length,
            buffer,
          });
        }

        const uiGroupBoundsSchema = getPreferredSchema("technology_ui_groups_to_technology_nodes_junctions_tables");
        const uiGroupBoundsRows = (data.uiGroupBounds || []).flatMap((bounds) => {
          const topLeftNode = nodeKeyRemap.get(bounds.topLeftNode);
          const bottomRightNode = nodeKeyRemap.get(bounds.bottomRightNode);
          if (!topLeftNode || !bottomRightNode) return [];
          return [
            buildRowFromSchema(uiGroupBoundsSchema.fields, {
              tech_ui_group: uiGroupKeyRemap.get(bounds.groupKey) || bounds.groupKey,
              top_left_node: topLeftNode,
              bottom_right_node: bottomRightNode,
              optional_top_right_node: bounds.optionalTopRightNode
                ? (nodeKeyRemap.get(bounds.optionalTopRightNode) ?? "")
                : "",
              optional_bottom_left_node: bounds.optionalBottomLeftNode
                ? (nodeKeyRemap.get(bounds.optionalBottomLeftNode) ?? "")
                : "",
            }),
          ];
        });
        if (uiGroupBoundsRows.length > 0) {
          const buffer = await buildDBFileBuffer(
            uiGroupBoundsSchema.version,
            uiGroupBoundsRows,
            uiGroupBoundsSchema.fields,
          );
          packFiles.push({
            name: `db\\technology_ui_groups_to_technology_nodes_junctions_tables\\${tableName}`,
            file_size: buffer.length,
            buffer,
          });
        }
      }

      const finalNodeKeySet = new Set(finalNodes.map((node) => node.nodeKey));
      const dedupedLinksByKey = new Map<string, { sourceLinkKey: string; link: TechnologyLinkData }>();
      for (const link of data.links) {
        const parentKey = nodeKeyRemap.get(link.parentKey) || link.parentKey;
        const childKey = nodeKeyRemap.get(link.childKey) || link.childKey;
        if (!finalNodeKeySet.has(parentKey) || !finalNodeKeySet.has(childKey)) continue;
        dedupedLinksByKey.set(`${parentKey}|${childKey}`, {
          sourceLinkKey: `${link.parentKey}|${link.childKey}`,
          link: {
            ...link,
            parentKey,
            childKey,
          },
        });
      }
      const linkSchema = getPreferredSchema("technology_node_links_tables");
      const linkRows = [...dedupedLinksByKey.values()].map(({ sourceLinkKey, link }) =>
        buildRowFromSchema(linkSchema.fields, {
          ...(technologyData.linkRowsByKey[sourceLinkKey] || {}),
          parent_key: link.parentKey,
          child_key: link.childKey,
          parent_link_position: link.parentLinkPosition.toString(),
          child_link_position: link.childLinkPosition.toString(),
          parent_link_position_offset: link.parentLinkPositionOffset.toString(),
          child_link_position_offset: link.childLinkPositionOffset.toString(),
          initial_descent_tiers: link.initialDescentTiers.toString(),
          visible_in_ui: link.visibleInUi ? "1" : "0",
        }),
      );
      if (linkRows.length > 0) {
        const buffer = await buildDBFileBuffer(linkSchema.version, linkRows, linkSchema.fields);
        packFiles.push({
          name: `db\\technology_node_links_tables\\${tableName}`,
          file_size: buffer.length,
          buffer,
        });
      }

      const nodesByTechnologyKey = new Map<
        string,
        { finalNode: SaveTechnologyPackPayload["nodes"][number]; sourceTechnologyKey: string }
      >();
      for (const { sourceNode, finalNode } of remappedNodes) {
        if (!nodesByTechnologyKey.has(finalNode.technologyKey)) {
          nodesByTechnologyKey.set(finalNode.technologyKey, {
            finalNode,
            sourceTechnologyKey: sourceNode.technologyKey,
          });
        }
      }
      const normalizeComparableString = (value: string | null | undefined) => (value || "").trim();
      const normalizeComparableNumber = (value: string | undefined) => parseOptionalNumber(value, 0).toString();
      const normalizeComparableBool = (value: string | undefined) =>
        parseOptionalBool(value, false) ? "true" : "false";
      const normalizeComparableIconName = (value: string | undefined) =>
        normalizeComparableString(value)
          .replace(/\.(png|jpg|jpeg)$/i, "")
          .toLowerCase();
      const buildEffectsSignature = (effects: { effectKey?: string; value?: string }[] | undefined) =>
        JSON.stringify(
          (effects || [])
            .map((effect) => ({
              effectKey: normalizeComparableString(effect.effectKey),
              value: normalizeComparableString(effect.value),
            }))
            .filter((effect) => effect.effectKey !== "")
            .sort((left, right) =>
              left.effectKey === right.effectKey
                ? left.value.localeCompare(right.value)
                : left.effectKey.localeCompare(right.effectKey),
            ),
        );
      const resolveTechnologyLoc = technologyData.resolveTechnologyLoc;
      const getOriginalTechnologyDisplayName = (technologyKey: string) =>
        resolveTechnologyLoc(`technologies_onscreen_name_${technologyKey}`) || technologyKey;
      const getOriginalTechnologyShortDescription = (technologyKey: string) =>
        resolveTechnologyLoc(`technologies_short_description_${technologyKey}`) || "";
      const getOriginalTechnologyLongDescription = (technologyKey: string) =>
        resolveTechnologyLoc(`technologies_long_description_${technologyKey}`) || "";
      const techSchema = getPreferredSchema("technologies_tables");
      const technologyFieldNames = new Set(techSchema.fields.map((field) => field.name));
      const technologyEntries = [...nodesByTechnologyKey.entries()].map(
        ([technologyKey, { finalNode, sourceTechnologyKey }]) => {
          const originalTechnologyRow = technologyData.technologyRowsByKey[sourceTechnologyKey];
          const nextTechnologyRow = {
            key: technologyKey,
            research_points_required: finalNode.researchPointsRequired.toString(),
            icon_name: getTechnologyIconNameFromPath(finalNode.iconPath),
            is_hidden: finalNode.isHidden ? "true" : "false",
            building_level: getTechnologyBuildingLevelForWrite(finalNode.buildingLevel, originalTechnologyRow),
          };
          const rowDifferences = {
            missingOriginalRow: !originalTechnologyRow,
            key:
              technologyFieldNames.has("key") &&
              normalizeComparableString(originalTechnologyRow?.key) !==
                normalizeComparableString(nextTechnologyRow.key),
            research_points_required:
              technologyFieldNames.has("research_points_required") &&
              normalizeComparableNumber(originalTechnologyRow?.research_points_required) !==
                normalizeComparableNumber(nextTechnologyRow.research_points_required),
            icon_name:
              technologyFieldNames.has("icon_name") &&
              normalizeComparableIconName(originalTechnologyRow?.icon_name) !==
                normalizeComparableIconName(nextTechnologyRow.icon_name),
            is_hidden:
              technologyFieldNames.has("is_hidden") &&
              normalizeComparableBool(originalTechnologyRow?.is_hidden) !==
                normalizeComparableBool(nextTechnologyRow.is_hidden),
            building_level:
              technologyFieldNames.has("building_level") &&
              normalizeComparableString(originalTechnologyRow?.building_level) !==
                normalizeComparableString(nextTechnologyRow.building_level),
          };
          const basicDataChanged =
            rowDifferences.missingOriginalRow ||
            rowDifferences.key ||
            rowDifferences.research_points_required ||
            rowDifferences.icon_name ||
            rowDifferences.is_hidden ||
            rowDifferences.building_level;
          const locChanged =
            technologyKey !== sourceTechnologyKey ||
            normalizeComparableString(getOriginalTechnologyDisplayName(sourceTechnologyKey)) !==
              normalizeComparableString(finalNode.displayName || technologyKey) ||
            normalizeComparableString(getOriginalTechnologyShortDescription(sourceTechnologyKey)) !==
              normalizeComparableString(finalNode.shortDescription) ||
            normalizeComparableString(getOriginalTechnologyLongDescription(sourceTechnologyKey)) !==
              normalizeComparableString(finalNode.longDescription);
          const effectsChanged =
            technologyKey !== sourceTechnologyKey ||
            buildEffectsSignature(technologyData.technologyToEffects[sourceTechnologyKey]) !==
              buildEffectsSignature(finalNode.effects);
          return {
            technologyKey,
            sourceTechnologyKey,
            finalNode,
            rowDifferences,
            shouldWriteTechnologyRow: shouldCloneTechnologies || basicDataChanged,
            shouldWriteEffects: shouldCloneTechnologies || effectsChanged || basicDataChanged,
            shouldWriteLoc: shouldCloneTechnologies || locChanged,
          };
        },
      );
      const techRows = technologyEntries
        .filter(({ shouldWriteTechnologyRow }) => shouldWriteTechnologyRow)
        .map(({ technologyKey, sourceTechnologyKey, finalNode }) => {
          const originalTechnologyRow = technologyData.technologyRowsByKey[sourceTechnologyKey];
          const isBrandNewTechnology = !originalTechnologyRow;
          const shouldAllocateNewUniqueIndex = shouldCloneTechnologies || isBrandNewTechnology;
          return buildRowFromSchema(techSchema.fields, {
            ...(originalTechnologyRow || {}),
            key: technologyKey,
            research_points_required: finalNode.researchPointsRequired.toString(),
            icon_name: getTechnologyIconNameFromPath(finalNode.iconPath),
            is_hidden: finalNode.isHidden ? "true" : "false",
            building_level: getTechnologyBuildingLevelForWrite(finalNode.buildingLevel, originalTechnologyRow),
            unique_index: shouldAllocateNewUniqueIndex
              ? allocateTechnologyUniqueIndex(usedTechnologyUniqueIndexes)
              : originalTechnologyRow.unique_index || "",
            is_military: isBrandNewTechnology ? "true" : originalTechnologyRow.is_military,
          });
        });
      if (techRows.length > 0) {
        const buffer = await buildDBFileBuffer(techSchema.version, techRows, techSchema.fields);
        packFiles.push({ name: `db\\technologies_tables\\${tableName}`, file_size: buffer.length, buffer });
      }
      const techEffectsSchema = getPreferredSchema("technology_effects_junction_tables");
      const techEffectsRows: (string | boolean)[][] = [];
      const seenTechnologyEffects = new Set<string>();
      let defaultTechnologyEffectScopeFallbackCount = 0;
      for (const { technologyKey, sourceTechnologyKey, finalNode, shouldWriteEffects } of technologyEntries) {
        if (!shouldWriteEffects) continue;
        for (const effect of finalNode.effects || []) {
          const effectKey = `${effect.effectKey || ""}`.trim();
          if (!effectKey) continue;
          const rowKey = `${technologyKey}|${effectKey}`;
          if (seenTechnologyEffects.has(rowKey)) continue;
          seenTechnologyEffects.add(rowKey);
          const resolvedEffectScope =
            technologyData.technologyEffectRowsByKey[sourceTechnologyKey]?.[effectKey]?.effect_scope ||
            technologyData.technologyEffectScopesByKey[effectKey] ||
            "default";
          if (resolvedEffectScope === "default") {
            defaultTechnologyEffectScopeFallbackCount += 1;
          }
          techEffectsRows.push(
            buildRowFromSchema(techEffectsSchema.fields, {
              ...(technologyData.technologyEffectRowsByKey[sourceTechnologyKey]?.[effectKey] || {}),
              technology: technologyKey,
              effect: effectKey,
              effect_scope: resolvedEffectScope,
              value: effect.value || "",
            }),
          );
        }
      }
      if (techEffectsRows.length > 0) {
        const buffer = await buildDBFileBuffer(techEffectsSchema.version, techEffectsRows, techEffectsSchema.fields);
        packFiles.push({
          name: `db\\technology_effects_junction_tables\\${tableName}`,
          file_size: buffer.length,
          buffer,
        });
      }
      const locRowsByKey: Record<string, string> = {};
      for (const { technologyKey, finalNode, shouldWriteLoc } of technologyEntries) {
        if (!shouldWriteLoc) continue;
        locRowsByKey[`technologies_onscreen_name_${technologyKey}`] = finalNode.displayName || technologyKey;
        if (finalNode.shortDescription !== undefined) {
          locRowsByKey[`technologies_short_description_${technologyKey}`] = finalNode.shortDescription || "";
        }
        if (finalNode.longDescription !== undefined) {
          locRowsByKey[`technologies_long_description_${technologyKey}`] = finalNode.longDescription || "";
        }
      }
      for (const remappedGroupKey of uiGroupKeyRemap.values()) {
        locRowsByKey[`technology_ui_groups_optional_display_name_${remappedGroupKey}`] = "";
        locRowsByKey[`technology_ui_groups_optional_display_desctiption_${remappedGroupKey}`] = "";
      }
      const locRows = Object.entries(locRowsByKey).map(([key, text]) => [key, text, false] as (string | boolean)[]);
      if (locRows.length > 0) {
        const buffer = await buildLocFileBuffer(locRows);
        packFiles.push({ name: `text\\db\\${tableName}.loc`, file_size: buffer.length, buffer });
      }
      if (packFiles.length < 1) return { success: false, error: "No technology data to save" };
      await writeGeneratedPack(packFiles, packPath);
      invalidateTechnologyData();
      return {
        success: true,
        packPath,
        packName: finalPackName,
        warning:
          defaultTechnologyEffectScopeFallbackCount > 0
            ? `${defaultTechnologyEffectScopeFallbackCount} technology effect row${defaultTechnologyEffectScopeFallbackCount === 1 ? "" : "s"} used fallback effect_scope 'default'.`
            : undefined,
      };
    } catch (error: any) {
      console.error("Failed to save technology tree:", error);
      return { success: false, error: error?.message || String(error) };
    }
  });
  ipcMain.handle("saveTechnologyChanges", async (event, data: SaveTechnologyChangesPayload) => {
    try {
      const dataFolder = appData.gamesToGameFolderPaths[appData.currentGame]?.dataFolder;
      if (!dataFolder) return { success: false, error: "Data folder not found" };
      const technologyData = await getTechnologySaveView();
      if (!technologyData) return { success: false, error: "Technology data could not be loaded" };
      const usedTechnologyUniqueIndexes = technologyData.usedUniqueIndexes;
      const defaultModdersPrefix = normalizeGeneratedPrefix(appData.moddersPrefix);
      const generationTimestamp = Date.now().toString();
      const resolveGenerationTemplate = (
        template: string,
        variables: { prefix: string; nodeSet: string; row: string; column: string; timestamp?: string },
      ) =>
        template
          .replaceAll("${prefix}", variables.prefix)
          .replaceAll("${xxx}", variables.prefix)
          .replaceAll("${nodeSet}", variables.nodeSet)
          .replaceAll("${yyy}", variables.nodeSet)
          .replaceAll("${timestamp}", variables.timestamp ?? "")
          .replaceAll("${row}", variables.row)
          .replaceAll("${r}", variables.row)
          .replaceAll("${column}", variables.column)
          .replaceAll("${c}", variables.column);
      const tableName = resolveGenerationTemplate(
        data.tableNameOverride?.trim() || "${prefix}_${nodeSet}_${timestamp}",
        {
          prefix: defaultModdersPrefix || "custom",
          nodeSet: data.setKey,
          row: "",
          column: "",
          timestamp: generationTimestamp,
        },
      );
      const finalPackName = data.packName.endsWith(".pack") ? data.packName : `${data.packName}.pack`;
      const packPath = nodePath.join(data.packDirectory || dataFolder, finalPackName);
      const buildRowFromSchema = (
        dbFields: DBField[],
        values: Record<string, string | boolean>,
      ): (string | boolean)[] => {
        return dbFields.map((field) => {
          if (values[field.name] !== undefined) return values[field.name];
          return field.default_value ?? "";
        });
      };
      const buildDBFileBuffer = async (
        version: number,
        rows: (string | boolean)[][],
        dbFields: DBField[],
      ): Promise<Buffer> => {
        const parts: Buffer[] = [];
        parts.push(Buffer.from([0xfc, 0xfd, 0xfe, 0xff]));
        const versionBuffer = Buffer.alloc(4);
        versionBuffer.writeInt32LE(version, 0);
        parts.push(versionBuffer);
        parts.push(Buffer.from([0x01]));
        const countBuffer = Buffer.alloc(4);
        countBuffer.writeInt32LE(rows.length, 0);
        parts.push(countBuffer);
        for (const row of rows) {
          for (let i = 0; i < dbFields.length; i++) {
            parts.push(await typeToBuffer(dbFields[i].field_type, row[i]));
          }
        }
        return Buffer.concat(parts);
      };
      const defaultTableVersions = await getDefaultTableVersionsForGame(appData.currentGame);
      const getPreferredSchema = (tableNameToResolve: string) => {
        const versions = DBNameToDBVersions[appData.currentGame][tableNameToResolve];
        if (!versions || versions.length === 0) throw new Error(`No schema found for ${tableNameToResolve}`);
        const defaultVersion = defaultTableVersions?.[tableNameToResolve];
        return versions.find((version) => version.version === defaultVersion) || versions[0];
      };
      const packFiles: NewPackedFile[] = [];
      const newNodeKeys = new Set<string>();
      for (const newNode of data.newNodes || []) {
        if (newNodeKeys.has(newNode.nodeKey)) {
          return { success: false, error: `Duplicate technology node key: ${newNode.nodeKey}` };
        }
        if (technologyData.nodesByKey[newNode.nodeKey]) {
          return { success: false, error: `Technology node key already exists: ${newNode.nodeKey}` };
        }
        newNodeKeys.add(newNode.nodeKey);
      }
      const newTechnologyDefinitions = new Map<string, string>();
      for (const newNode of data.newNodes || []) {
        if (technologyData.technologyRowsByKey[newNode.technologyKey]) continue;
        const definition = JSON.stringify({
          displayName: newNode.displayName,
          shortDescription: newNode.shortDescription ?? "",
          longDescription: newNode.longDescription ?? "",
          researchPointsRequired: newNode.researchPointsRequired,
          iconPath: newNode.iconPath ?? "",
          isHidden: !!newNode.isHidden,
          buildingLevel: newNode.buildingLevel ?? "",
          effects: (newNode.effects || [])
            .map((effect) => ({ effectKey: effect.effectKey, value: effect.value || "" }))
            .sort((left, right) =>
              left.effectKey === right.effectKey
                ? left.value.localeCompare(right.value)
                : left.effectKey.localeCompare(right.effectKey),
            ),
        });
        const previousDefinition = newTechnologyDefinitions.get(newNode.technologyKey);
        if (previousDefinition && previousDefinition !== definition) {
          return {
            success: false,
            error: `Duplicate custom technology key has conflicting definitions: ${newNode.technologyKey}`,
          };
        }
        newTechnologyDefinitions.set(newNode.technologyKey, definition);
      }
      const hasNodeDeletions = data.deletedNodeKeys && data.deletedNodeKeys.length > 0;
      const hasNodeEdits = data.editedNodes && data.editedNodes.length > 0;
      if (data.changedNodes.length > 0 || hasNodeDeletions || hasNodeEdits) {
        const schema = getPreferredSchema("technology_nodes_tables");
        const deletedNodeSet = new Set(data.deletedNodeKeys || []);
        const dedupedRowsByNodeKey: Record<string, Record<string, string | boolean>> = {};
        if (hasNodeDeletions) {
          // Write complete replacement: all original nodes minus deleted ones
          for (const [nodeKey, originalRow] of Object.entries(technologyData.nodeRowsByKey)) {
            if (deletedNodeSet.has(nodeKey)) continue;
            dedupedRowsByNodeKey[nodeKey] = { ...originalRow };
          }
        }
        for (const changedNode of data.changedNodes) {
          if (deletedNodeSet.has(changedNode.nodeKey)) continue;
          const originalNodeRow = technologyData.nodeRowsByKey[changedNode.nodeKey];
          if (!originalNodeRow) continue;
          dedupedRowsByNodeKey[changedNode.nodeKey] = {
            ...originalNodeRow,
            key: changedNode.nodeKey,
            tier: changedNode.tier.toString(),
            indent: changedNode.indent.toString(),
          };
        }
        // Apply property edits
        if (data.editedNodes) {
          for (const editedNode of data.editedNodes) {
            if (deletedNodeSet.has(editedNode.nodeKey)) continue;
            const existingRow =
              dedupedRowsByNodeKey[editedNode.nodeKey] || technologyData.nodeRowsByKey[editedNode.nodeKey];
            if (!existingRow) continue;
            const updatedRow: Record<string, string | boolean> = { ...existingRow };
            if (editedNode.technologyKey !== undefined && editedNode.technologyKey.trim() !== "") {
              updatedRow.technology_key = editedNode.technologyKey.trim();
            }
            if (editedNode.researchPointsRequired !== undefined) {
              updatedRow.research_points_required = editedNode.researchPointsRequired.toString();
            }
            if (editedNode.requiredParents !== undefined) {
              updatedRow.required_parents = editedNode.requiredParents.toString();
            }
            if (editedNode.campaignKey !== undefined) {
              updatedRow.campaign_key = editedNode.campaignKey ?? "";
            }
            if (editedNode.factionKey !== undefined) {
              updatedRow.faction_key = editedNode.factionKey ?? "";
            }
            if (editedNode.pixelOffsetX !== undefined) {
              updatedRow.pixel_offset_x = editedNode.pixelOffsetX.toString();
            }
            if (editedNode.pixelOffsetY !== undefined) {
              updatedRow.pixel_offset_y = editedNode.pixelOffsetY.toString();
            }
            dedupedRowsByNodeKey[editedNode.nodeKey] = updatedRow;
          }
        }
        const rows = Object.values(dedupedRowsByNodeKey).map((row) => buildRowFromSchema(schema.fields, row));
        if (rows.length > 0) {
          const buffer = await buildDBFileBuffer(schema.version, rows, schema.fields);
          packFiles.push({
            name: `db\\technology_nodes_tables\\${tableName}`,
            file_size: buffer.length,
            buffer,
          });
        }
      }
      // Handle edited nodes and hidden overrides in one technologies_tables file. Keeping both
      // sources in the same row map prevents duplicate packed file paths and preserves edits when
      // a node's hidden state is changed at the same time.
      if ((hasNodeEdits && data.editedNodes) || data.hiddenTechnologies.length > 0) {
        const techSchema = getPreferredSchema("technologies_tables");
        const dedupedRows: Record<string, Record<string, string | boolean>> = {};
        const hiddenStateByTechnologyKey = new Map<string, boolean>();
        for (const hiddenTechnology of data.hiddenTechnologies) {
          const originalRow = technologyData.technologyRowsByKey[hiddenTechnology.technologyKey];
          if (!originalRow) continue;
          hiddenStateByTechnologyKey.set(hiddenTechnology.technologyKey, hiddenTechnology.isHidden);
          dedupedRows[hiddenTechnology.technologyKey] = {
            ...originalRow,
            key: hiddenTechnology.technologyKey,
            is_hidden: hiddenTechnology.isHidden ? "true" : "false",
            building_level: hiddenTechnology.isHidden ? "wh_main_chs_port_ruin" : originalRow.building_level || "",
          };
        }
        for (const editedNode of data.editedNodes || []) {
          const nodeRow = technologyData.nodeRowsByKey[editedNode.nodeKey];
          const technologyKey = (editedNode.technologyKey || (nodeRow?.technology_key as string) || "").trim();
          if (!technologyKey) continue;
          const originalTechRow = technologyData.technologyRowsByKey[technologyKey];
          const sourceTechnologyKey = (nodeRow?.technology_key as string) || "";
          const sourceTechRowForClone = technologyData.technologyRowsByKey[sourceTechnologyKey];
          const baseTechRow = dedupedRows[technologyKey] || originalTechRow || sourceTechRowForClone || {};
          const isBrandNewTechnology = !originalTechRow;
          const updatedRow: Record<string, string | boolean> = {
            ...baseTechRow,
            key: technologyKey,
          };
          if (editedNode.researchPointsRequired !== undefined) {
            updatedRow.research_points_required = editedNode.researchPointsRequired.toString();
          }
          if (editedNode.isHidden !== undefined) {
            updatedRow.is_hidden = editedNode.isHidden ? "true" : "false";
          }
          if (editedNode.iconPath !== undefined) {
            updatedRow.icon_name = getTechnologyIconNameFromPath(editedNode.iconPath || undefined);
          }
          if (editedNode.buildingLevel !== undefined) {
            updatedRow.building_level = getTechnologyBuildingLevelForWrite(
              editedNode.buildingLevel,
              originalTechRow || sourceTechRowForClone,
            );
          }
          if (isBrandNewTechnology) {
            updatedRow.unique_index =
              updatedRow.unique_index || allocateTechnologyUniqueIndex(usedTechnologyUniqueIndexes);
            updatedRow.is_military = updatedRow.is_military ?? "true";
          }
          const hiddenState = editedNode.isHidden ?? hiddenStateByTechnologyKey.get(technologyKey);
          if (hiddenState !== undefined) {
            updatedRow.is_hidden = hiddenState ? "true" : "false";
            if (hiddenState) updatedRow.building_level = "wh_main_chs_port_ruin";
          }
          dedupedRows[technologyKey] = updatedRow;
        }
        const rows = Object.values(dedupedRows).map((row) => buildRowFromSchema(techSchema.fields, row));
        if (rows.length > 0) {
          const buffer = await buildDBFileBuffer(techSchema.version, rows, techSchema.fields);
          packFiles.push({ name: `db\\technologies_tables\\${tableName}`, file_size: buffer.length, buffer });
        }
      }
      const hasLinkDeletions = data.deletedLinkKeys && data.deletedLinkKeys.length > 0;
      if (data.changedLinks.length > 0 || hasLinkDeletions) {
        const schema = getPreferredSchema("technology_node_links_tables");
        const deletedLinkSet = new Set(data.deletedLinkKeys || []);
        const dedupedRowsByLinkKey: Record<string, Record<string, string | boolean>> = {};
        if (hasLinkDeletions) {
          // Write complete replacement: all original links minus deleted ones
          for (const [linkKey, originalRow] of Object.entries(technologyData.linkRowsByKey)) {
            if (deletedLinkSet.has(linkKey)) continue;
            dedupedRowsByLinkKey[linkKey] = { ...originalRow };
          }
        }
        for (const changedLink of data.changedLinks) {
          const linkKey = `${changedLink.parentKey}|${changedLink.childKey}`;
          if (deletedLinkSet.has(linkKey)) continue;
          const originalRow = technologyData.linkRowsByKey[linkKey] || {};
          dedupedRowsByLinkKey[linkKey] = {
            ...originalRow,
            parent_key: changedLink.parentKey,
            child_key: changedLink.childKey,
            parent_link_position: changedLink.parentLinkPosition.toString(),
            child_link_position: changedLink.childLinkPosition.toString(),
            parent_link_position_offset: changedLink.parentLinkPositionOffset.toString(),
            child_link_position_offset: changedLink.childLinkPositionOffset.toString(),
            initial_descent_tiers: changedLink.initialDescentTiers.toString(),
            visible_in_ui: changedLink.visibleInUi ? "1" : "0",
          };
        }
        const rows = Object.values(dedupedRowsByLinkKey).map((row) => buildRowFromSchema(schema.fields, row));
        if (rows.length > 0) {
          const buffer = await buildDBFileBuffer(schema.version, rows, schema.fields);
          packFiles.push({
            name: `db\\technology_node_links_tables\\${tableName}`,
            file_size: buffer.length,
            buffer,
          });
        }
      }
      if (data.newNodes && data.newNodes.length > 0) {
        // Write new entries to technology_nodes_tables
        const nodeSchema = getPreferredSchema("technology_nodes_tables");
        const newNodeRows = data.newNodes.map((newNode) =>
          buildRowFromSchema(nodeSchema.fields, {
            key: newNode.nodeKey,
            technology_key: newNode.technologyKey,
            technology_node_set: newNode.setKey,
            tier: newNode.tier.toString(),
            indent: newNode.indent.toString(),
            required_parents: newNode.requiredParents.toString(),
            campaign_key: newNode.campaignKey || "",
            faction_key: newNode.factionKey || "",
            optional_ui_group: newNode.optionalUiGroup || "",
            pixel_offset_x: newNode.pixelOffsetX.toString(),
            pixel_offset_y: newNode.pixelOffsetY.toString(),
            research_points_required: newNode.researchPointsRequired.toString(),
          }),
        );
        if (newNodeRows.length > 0) {
          // Merge with any existing changed node rows for the same table
          const existingNodeFile = packFiles.find((f) => f.name.startsWith("db\\technology_nodes_tables\\"));
          if (existingNodeFile) {
            // Re-build with combined rows: need to re-parse existing buffer rows + new rows
            // For simplicity, just add a separate table entry
            const buffer = await buildDBFileBuffer(nodeSchema.version, newNodeRows, nodeSchema.fields);
            packFiles.push({
              name: `db\\technology_nodes_tables\\${tableName}_new`,
              file_size: buffer.length,
              buffer,
            });
          } else {
            const buffer = await buildDBFileBuffer(nodeSchema.version, newNodeRows, nodeSchema.fields);
            packFiles.push({
              name: `db\\technology_nodes_tables\\${tableName}`,
              file_size: buffer.length,
              buffer,
            });
          }
        }
        // Write new entries to technologies_tables
        const techSchema = getPreferredSchema("technologies_tables");
        const newTechRowsByKey = new Map<string, (string | boolean)[]>();
        for (const newNode of data.newNodes) {
          if (technologyData.technologyRowsByKey[newNode.technologyKey]) continue;
          if (newTechRowsByKey.has(newNode.technologyKey)) continue;
          newTechRowsByKey.set(
            newNode.technologyKey,
            buildRowFromSchema(techSchema.fields, {
              key: newNode.technologyKey,
              research_points_required: newNode.researchPointsRequired.toString(),
              icon_name: getTechnologyIconNameFromPath(newNode.iconPath),
              is_hidden: newNode.isHidden ? "true" : "false",
              building_level: getTechnologyBuildingLevelForWrite(newNode.buildingLevel),
              unique_index: allocateTechnologyUniqueIndex(usedTechnologyUniqueIndexes),
              is_military: "true",
            }),
          );
        }
        const newTechRows = [...newTechRowsByKey.values()];
        if (newTechRows.length > 0) {
          const existingTechFile = packFiles.find((f) => f.name.startsWith("db\\technologies_tables\\"));
          if (existingTechFile) {
            const buffer = await buildDBFileBuffer(techSchema.version, newTechRows, techSchema.fields);
            packFiles.push({
              name: `db\\technologies_tables\\${tableName}_new`,
              file_size: buffer.length,
              buffer,
            });
          } else {
            const buffer = await buildDBFileBuffer(techSchema.version, newTechRows, techSchema.fields);
            packFiles.push({
              name: `db\\technologies_tables\\${tableName}`,
              file_size: buffer.length,
              buffer,
            });
          }
        }
      }
      if (data.uiTabToNodes && data.newNodes && data.newNodes.length > 0) {
        const uiTabsToNodesSchema = getPreferredSchema("technology_ui_tabs_to_technology_nodes_junctions_tables");
        const newNodeKeys = new Set(data.newNodes.map((newNode) => newNode.nodeKey));
        const uiTabsToNodesRows = Object.entries(data.uiTabToNodes).flatMap(([tab, nodeKeys]) =>
          nodeKeys
            .filter((nodeKey) => newNodeKeys.has(nodeKey))
            .map((nodeKey) =>
              buildRowFromSchema(uiTabsToNodesSchema.fields, {
                tab,
                node: nodeKey,
              }),
            ),
        );
        if (uiTabsToNodesRows.length > 0) {
          const buffer = await buildDBFileBuffer(
            uiTabsToNodesSchema.version,
            uiTabsToNodesRows,
            uiTabsToNodesSchema.fields,
          );
          packFiles.push({
            name: `db\\technology_ui_tabs_to_technology_nodes_junctions_tables\\${tableName}`,
            file_size: buffer.length,
            buffer,
          });
        }
      }
      const techEffectsSchema = getPreferredSchema("technology_effects_junction_tables");
      const techEffectsRows: (string | boolean)[][] = [];
      const seenTechnologyEffects = new Set<string>();
      let defaultTechnologyEffectScopeFallbackCount = 0;
      const pushTechnologyEffects = (
        technologyKey: string,
        effects: TechEffect[] | undefined,
        sourceTechnologyKey?: string,
      ) => {
        if (!effects || effects.length < 1) return;
        for (const effect of effects) {
          const effectKey = `${effect.effectKey || ""}`.trim();
          if (!effectKey) continue;
          const rowKey = `${technologyKey}|${effectKey}`;
          if (seenTechnologyEffects.has(rowKey)) continue;
          seenTechnologyEffects.add(rowKey);
          const resolvedEffectScope =
            (sourceTechnologyKey
              ? technologyData.technologyEffectRowsByKey[sourceTechnologyKey]?.[effectKey]?.effect_scope
              : undefined) ||
            technologyData.technologyEffectScopesByKey[effectKey] ||
            "default";
          if (resolvedEffectScope === "default") {
            defaultTechnologyEffectScopeFallbackCount += 1;
          }
          techEffectsRows.push(
            buildRowFromSchema(techEffectsSchema.fields, {
              ...(sourceTechnologyKey
                ? technologyData.technologyEffectRowsByKey[sourceTechnologyKey]?.[effectKey] || {}
                : {}),
              technology: technologyKey,
              effect: effectKey,
              effect_scope: resolvedEffectScope,
              value: effect.value || "",
            }),
          );
        }
      };
      if (data.newNodes) {
        for (const newNode of data.newNodes) {
          if (technologyData.technologyRowsByKey[newNode.technologyKey]) continue;
          pushTechnologyEffects(newNode.technologyKey, newNode.effects);
        }
      }
      if (data.editedNodes) {
        for (const editedNode of data.editedNodes) {
          const nodeRow = technologyData.nodeRowsByKey[editedNode.nodeKey];
          const technologyKey = (editedNode.technologyKey || (nodeRow?.technology_key as string) || "").trim();
          if (!technologyKey) continue;
          if (technologyData.technologyRowsByKey[technologyKey]) continue;
          pushTechnologyEffects(technologyKey, editedNode.effects, nodeRow?.technology_key as string | undefined);
        }
      }
      if (techEffectsRows.length > 0) {
        const buffer = await buildDBFileBuffer(techEffectsSchema.version, techEffectsRows, techEffectsSchema.fields);
        packFiles.push({
          name: `db\\technology_effects_junction_tables\\${tableName}`,
          file_size: buffer.length,
          buffer,
        });
      }
      // Write loc entries for new and edited node names/descriptions
      const locRows: (string | boolean)[][] = [];
      if (data.newNodes) {
        for (const newNode of data.newNodes) {
          if (technologyData.technologyRowsByKey[newNode.technologyKey]) continue;
          if (newNode.displayName) {
            locRows.push([`technologies_onscreen_name_${newNode.technologyKey}`, newNode.displayName, false]);
          }
          if (newNode.shortDescription) {
            locRows.push([`technologies_short_description_${newNode.technologyKey}`, newNode.shortDescription, false]);
          }
          if (newNode.longDescription) {
            locRows.push([`technologies_long_description_${newNode.technologyKey}`, newNode.longDescription, false]);
          }
        }
      }
      if (data.editedNodes) {
        for (const editedNode of data.editedNodes) {
          const nodeRow = technologyData.nodeRowsByKey[editedNode.nodeKey];
          const technologyKey = (editedNode.technologyKey || (nodeRow?.technology_key as string) || "").trim();
          if (!technologyKey) continue;
          if (editedNode.displayName !== undefined) {
            locRows.push([`technologies_onscreen_name_${technologyKey}`, editedNode.displayName, false]);
          }
          if (editedNode.shortDescription !== undefined) {
            locRows.push([`technologies_short_description_${technologyKey}`, editedNode.shortDescription || "", false]);
          }
          if (editedNode.longDescription !== undefined) {
            locRows.push([`technologies_long_description_${technologyKey}`, editedNode.longDescription || "", false]);
          }
        }
      }
      if (locRows.length > 0) {
        const buildLocFileBuffer = async (rows: (string | boolean)[][]): Promise<Buffer> => {
          const parts: Buffer[] = [];
          parts.push(Buffer.from([0xff, 0xfe]));
          parts.push(Buffer.from([0x4c, 0x4f, 0x43]));
          parts.push(Buffer.from([0x00]));
          const cBuf = Buffer.alloc(4);
          cBuf.writeInt32LE(1, 0);
          parts.push(cBuf);
          const countBuf = Buffer.alloc(4);
          countBuf.writeInt32LE(rows.length, 0);
          parts.push(countBuf);
          for (const row of rows) {
            for (let i = 0; i < LocFields.length; i++) {
              parts.push(await typeToBuffer(LocFields[i].field_type, row[i]));
            }
          }
          return Buffer.concat(parts);
        };
        const buffer = await buildLocFileBuffer(locRows);
        packFiles.push({ name: `text\\db\\${tableName}.loc`, file_size: buffer.length, buffer });
      }
      if (packFiles.length < 1) return { success: false, error: "No technology changes detected" };
      await writeGeneratedPack(packFiles, packPath);
      invalidateTechnologyData();
      return {
        success: true,
        packPath,
        packName: finalPackName,
        warning:
          defaultTechnologyEffectScopeFallbackCount > 0
            ? `${defaultTechnologyEffectScopeFallbackCount} technology effect row${defaultTechnologyEffectScopeFallbackCount === 1 ? "" : "s"} used fallback effect_scope 'default'.`
            : undefined,
      };
    } catch (error: any) {
      console.error("Failed to save technology changes:", error);
      return { success: false, error: error?.message || String(error) };
    }
  });
  const getLiveViewerWindow = () => {
    if (!windows.viewerWindow) return undefined;
    if (windows.viewerWindow.isDestroyed()) {
      windows.viewerWindow = undefined;
      appData.isViewerReady = false;
      return undefined;
    }
    return windows.viewerWindow;
  };
  const createViewerWindow = () => {
    if (getLiveViewerWindow()) return;
    const viewerWindowState = windowStateKeeper({
      file: "viewer_window.json",
      defaultWidth: 1280,
      defaultHeight: 900,
    });
    windows.viewerWindow = new BrowserWindow({
      x: viewerWindowState.x,
      y: viewerWindowState.y,
      width: viewerWindowState.width,
      height: viewerWindowState.height,
      autoHideMenuBar: true,
      titleBarStyle: "hidden",
      titleBarOverlay: {
        color: "#374151",
        symbolColor: "#9ca3af",
        height: 28,
      },
      webPreferences: {
        nodeIntegration: true,
        contextIsolation: false,
        preload: VIEWER_PRELOAD_WEBPACK_ENTRY,
        spellcheck: false,
      },
      title: "WH3 Mod Manager Mod Viewer",
      icon: "./assets/modmanager.ico",
    });
    const viewerWindow = windows.viewerWindow;
    const viewerWebContentsId = viewerWindow.webContents.id;
    viewerWindowState.manage(viewerWindow);
    viewerWindow.loadURL(VIEWER_WEBPACK_ENTRY);
    viewerWindow.on("page-title-updated", (evt) => {
      evt.preventDefault();
    });
    viewerWindow.on("closed", () => {
      dbDuplicationCancelStateByWebContentsId.delete(viewerWebContentsId);
      const globalSearchState = globalSearchCancelStateByWebContentsId.get(viewerWebContentsId);
      if (globalSearchState) cancelGlobalSearchRun(globalSearchState);
      globalSearchCancelStateByWebContentsId.delete(viewerWebContentsId);
      globalSearchStartLockByWebContentsId.delete(viewerWebContentsId);
      if (windows.viewerWindow === viewerWindow) {
        windows.viewerWindow = undefined;
      }
      appData.isViewerReady = false;
      // The tab list is replayed on reload, where the window survives. Closing the window is the user
      // saying they are done, so the next viewer opens on the pack they ask for and nothing else.
      appData.openViewerPackPaths = [];
      appData.activeViewerPackPath = undefined;
    });
  };
  const updateViewerTitle = () => {
    const viewerWindow = getLiveViewerWindow();
    if (!viewerWindow) return;

    const activePackPath = appData.activeViewerPackPath;
    if (!activePackPath) {
      viewerWindow.setTitle("WH3 Mod Manager Mod Viewer");
      return;
    }

    const additionalPackCount = Math.max(0, appData.openViewerPackPaths.length - 1);
    viewerWindow.setTitle(
      `${nodePath.basename(activePackPath)}` + (additionalPackCount > 0 ? ` (+${additionalPackCount} more)` : ""),
    );
  };
  const createSkillsWindow = () => {
    if (windows.skillsWindow) return;
    const skillsWindowState = windowStateKeeper({
      file: "skills_window.json",
      defaultWidth: 1280,
      defaultHeight: 900,
    });
    windows.skillsWindow = new BrowserWindow({
      x: skillsWindowState.x,
      y: skillsWindowState.y,
      width: skillsWindowState.width,
      height: skillsWindowState.height,
      autoHideMenuBar: true,
      titleBarStyle: "hidden",
      titleBarOverlay: {
        color: "#374151",
        symbolColor: "#9ca3af",
        height: 28,
      },
      webPreferences: {
        nodeIntegration: true,
        contextIsolation: false,
        preload: SKILLS_PRELOAD_WEBPACK_ENTRY,
        spellcheck: false,
      },
      title: "WH3 Mod Manager Mod Viewer",
      icon: "./assets/modmanager.ico",
    });
    skillsWindowState.manage(windows.skillsWindow);
    windows.skillsWindow.loadURL(SKILLS_WEBPACK_ENTRY);
    windows.skillsWindow.on("page-title-updated", (evt) => {
      evt.preventDefault();
    });
    windows.skillsWindow.on("closed", () => {
      windows.skillsWindow = undefined;
      appData.areSkillsReady = false;
    });
  };
  const createTechTreesWindow = () => {
    if (windows.techTreesWindow) return;
    const techTreesWindowState = windowStateKeeper({
      file: "tech_trees_window.json",
      defaultWidth: 1280,
      defaultHeight: 900,
    });
    windows.techTreesWindow = new BrowserWindow({
      x: techTreesWindowState.x,
      y: techTreesWindowState.y,
      width: techTreesWindowState.width,
      height: techTreesWindowState.height,
      autoHideMenuBar: true,
      titleBarStyle: "hidden",
      titleBarOverlay: {
        color: "#374151",
        symbolColor: "#9ca3af",
        height: 28,
      },
      webPreferences: {
        nodeIntegration: true,
        contextIsolation: false,
        preload: TECH_TREES_PRELOAD_WEBPACK_ENTRY,
        spellcheck: false,
      },
      title: "WH3 Mod Manager Tech Trees",
      icon: "./assets/modmanager.ico",
    });
    techTreesWindowState.manage(windows.techTreesWindow);
    windows.techTreesWindow.loadURL(TECH_TREES_WEBPACK_ENTRY);
    windows.techTreesWindow.on("page-title-updated", (evt) => {
      evt.preventDefault();
    });
    windows.techTreesWindow.on("closed", () => {
      windows.techTreesWindow = undefined;
    });
  };
  const updateRecentPackPaths = (packPath: string) => {
    const knownVanillaPackNames = [...vanillaPackNames, ...appData.allVanillaPackNames];
    const nextRecentPackPaths = addRecentPackPath(appData.recentPackPaths, packPath, knownVanillaPackNames);
    if (recentPackPathsEqual(appData.recentPackPaths, nextRecentPackPaths)) return;

    appData.recentPackPaths = nextRecentPackPaths;
    mainWindow?.webContents.send("setRecentPackPaths", nextRecentPackPaths);
    windows.viewerWindow?.webContents.send("setRecentPackPaths", nextRecentPackPaths);
  };
  const openModInViewerWindow = (modPath: string) => {
    for (const vanillaPackData of gameToVanillaPacksData[appData.currentGame]) {
      const baseVanillaPackName = vanillaPackData.name;
      if (modPath == baseVanillaPackName) {
        modPath = nodePath.join(
          appData.gamesToGameFolderPaths[appData.currentGame].dataFolder as string,
          baseVanillaPackName,
        );
      }
    }
    updateRecentPackPaths(modPath);
    console.log("ON requestOpenModInViewer", modPath);
    if (!appData.openViewerPackPaths.includes(modPath)) {
      appData.openViewerPackPaths.push(modPath);
      // Runs before the window exists on a cold start, so sendPackViewData can find no viewer to send
      // or queue to. The viewerIsReady replay below re-requests every open pack, which is what covers
      // that case - do not drop it.
      getPackData(modPath, undefined, undefined, "viewer");
    }
    appData.activeViewerPackPath = modPath;
    let viewerWindow = getLiveViewerWindow();
    if (!viewerWindow) {
      createViewerWindow();
      viewerWindow = getLiveViewerWindow();
    }
    if (viewerWindow?.webContents && !viewerWindow.webContents.isDestroyed() && appData.isViewerReady) {
      viewerWindow.webContents.send("openModInViewer", modPath);
      viewerWindow.webContents.send("setUnsavedPacksData", modPath, appData.unsavedPacksData[modPath] ?? []);
      viewerWindow.webContents.send("setDeletedPackFilePaths", modPath, appData.deletedPackFilePaths[modPath] ?? []);
      viewerWindow.focus();
    } else if (viewerWindow) {
      viewerWindow.focus();
    }
    updateViewerTitle();
  };
  setOpenModInViewer(openModInViewerWindow);

  ipcMain.on("requestOpenModInViewer", (_event, modPath: string) => openModInViewerWindow(modPath));
  ipcMain.on("viewerClosedPack", (_event, packPath: string) => {
    appData.openViewerPackPaths = appData.openViewerPackPaths.filter((path) => path !== packPath);
    if (appData.activeViewerPackPath === packPath) {
      appData.activeViewerPackPath = appData.openViewerPackPaths.at(-1);
    }
    // The user confirmed the edits are gone, so main must not keep them and later write them.
    delete appData.unsavedPacksData[packPath];
    delete appData.deletedPackFilePaths[packPath];
    void createMainCommands()
      .packClose({ path: packPath })
      .catch((error) => console.warn("Could not close viewer pack state:", packPath, error));
    broadcastPackStagingState(packPath);
    updateViewerTitle();
  });
  ipcMain.on("setViewerActivePack", (_event, packPath: string) => {
    appData.activeViewerPackPath = packPath;
    updateViewerTitle();
  });
  ipcMain.on("requestOpenSkillsWindow", async (event, mods: Mod[]) => {
    console.log("ON requestOpenSkillsWindow");
    const enabledMods = mods.filter((mod) => mod.isEnabled);
    appData.enabledMods = enabledMods;
    if (windows.skillsWindow) {
      windows.skillsWindow.focus();
      return;
    }

    const skillsDataSignature = getSkillsDataHandleKey(enabledMods);
    if (hasUsableSkillsHandle(skillsDataSignature)) {
      const cachedSelection = await getCachedSkillsSelection();
      if (cachedSelection) {
        await getSkillsForSubtype(cachedSelection.currentSubtype, cachedSelection.currentSubtypeIndex).catch((error) =>
          console.log("getSkillsForSubtype failed:", error),
        );
      }
      createSkillsWindow();
      return;
    }

    getSkillsData(enabledMods).catch((error) => console.log("getSkillsData failed:", error));
    createSkillsWindow();
  });
  ipcMain.on("requestSkillsData", (event, mods: Mod[]) => {
    console.log("ON requestSkillsData");
    appData.enabledMods = mods.filter((mod) => mod.isEnabled);
    getSkillsData(mods.filter((mod) => mod.isEnabled)).catch((error) => console.log("getSkillsData failed:", error));
  });
  ipcMain.on("requestOpenTechTreesWindow", () => {
    console.log("ON requestOpenTechTreesWindow");
    if (appData.currentGame !== "wh3") return;
    if (windows.techTreesWindow) {
      windows.techTreesWindow.focus();
    } else {
      createTechTreesWindow();
    }
  });
  ipcMain.on("setSkillsViewOptions", (event, skillsViewOptions: SkillsViewOptions) => {
    appData.isShowingSkillNodeSetNames = skillsViewOptions.isShowingSkillNodeSetNames;
    appData.isShowingSkillsRankPanel = skillsViewOptions.isShowingSkillsRankPanel;
    appData.isShowingSkillDbKeys = skillsViewOptions.isShowingSkillDbKeys;
    appData.hideRepeatedKeyPrefixes = skillsViewOptions.hideRepeatedKeyPrefixes;
    appData.isGroupingSkillSetsByCulture = skillsViewOptions.isGroupingSkillSetsByCulture;
    appData.isShowingHiddenSkills = skillsViewOptions.isShowingHiddenSkills;
    appData.isShowingHiddenModifiersInsideSkills = skillsViewOptions.isShowingHiddenModifiersInsideSkills;
    appData.isCheckingSkillRequirements = skillsViewOptions.isCheckingSkillRequirements;
    windows.mainWindow?.webContents.send("setSkillsViewOptions", skillsViewOptions);
    windows.skillsWindow?.webContents.send("setSkillsViewOptions", skillsViewOptions);
  });
  ipcMain.on("requestLanguageChange", async (event, language: string) => {
    console.log("requestLanguageChange:", language);
    await i18n.changeLanguage(language);
    appData.currentLanguage = language as SupportedLanguage;
    invalidateTechnologyData();
    windows.mainWindow?.webContents.send("setCurrentLanguage", language);
    windows.skillsWindow?.webContents.send("setCurrentLanguage", language);
    windows.viewerWindow?.webContents.send("setCurrentLanguage", language);
    windows.techTreesWindow?.webContents.send("setCurrentLanguage", language);
  });
  ipcMain.on("requestGameChange", async (event, game: SupportedGames, payload: ConfigSavePayload) => {
    // console.log("game before change is", appData.currentGame, "to", game);
    console.log(`Requesting game change to ${game}`);
    console.log(`Current game is ${payload.currentGame}`);
    // Capture even a not-yet-debounced edit before leaving. writeAppConfig updates gameToConfig
    // synchronously before its queued disk write, so returning later uses this exact state.
    applyConfigSavePayloadToAppData(payload);
    writeAppConfig(payload);
    await switchToGame(game);
  });
  const terminateCurrentGame = () => {
    terminateGameProcess(gameToProcessName[appData.currentGame]).catch((error) =>
      console.error("terminate game error:", error),
    );
  };
  ipcMain.on("terminateGame", () => {
    terminateCurrentGame();
  });
  const dbTableToString = (dbTable: DBTable) => {
    // Honours dbFolder so a spare copy is read from where it actually lives, not from db\.
    return getDBPackedFilePath(dbTable as DBTableSelection);
  };
  const viewerTableRequests = createInFlightTableRequests();
  /**
   * Opens the vanilla index for the viewer and answers the path of its file, or undefined (no index, not confirmed, or
   * the game changed meanwhile). The request is captured in this tick for the game asked for; browsing packs never causes a
   * retry of a failed save, so a click is not a compress and a write.
   */
  const openVanillaViewerIndex = async (game: string, dataFolder: string | undefined): Promise<string | undefined> => {
    if (!dataFolder || appData.currentGame !== game || appData.gamesToGameFolderPaths[game]?.dataFolder !== dataFolder)
      return undefined;
    const resolved = await resolveMainVanillaPackIndex(captureMainVanillaPackIndexRequest(), {
      retryFailedSave: false,
    });
    const identity = resolved.arg?.identity;
    const indexPath = resolved.arg?.path;
    if (
      !identity ||
      !indexPath ||
      appData.currentGame !== game ||
      appData.gamesToGameFolderPaths[game]?.dataFolder !== dataFolder ||
      identity.game !== game ||
      identity.dataFolder !== dataFolder
    )
      return undefined;
    const opened = await createMainCommands().vanillaPackIndexOpen({ path: indexPath, identity });
    if (appData.currentGame !== game || appData.gamesToGameFolderPaths[game]?.dataFolder !== dataFolder)
      return undefined;
    return opened.status === "ready" ? indexPath : undefined;
  };
  const resolveVanillaViewerFilePackPath = async (packPath: string, fileName: string): Promise<string> => {
    if (!canUseVanillaDbCacheForPack(packPath)) return packPath;
    const game = appData.currentGame;
    const dataFolder = appData.gamesToGameFolderPaths[game]?.dataFolder;
    const indexPath = await openVanillaViewerIndex(game, dataFolder);
    if (!indexPath) return packPath;
    const { packs } = await createMainCommands().vanillaPackIndexFind({
      path: indexPath,
      files: [fileName],
    });
    if (appData.currentGame !== game || appData.gamesToGameFolderPaths[game]?.dataFolder !== dataFolder)
      return packPath;
    const vanillaPackName = packs[0] ?? undefined;
    return dataFolder && vanillaPackName ? nodePath.join(dataFolder, vanillaPackName) : packPath;
  };
  type PackDataDestination = "main" | "viewer";
  const sendPackViewData = (
    packViewJson: string | PackViewData | undefined,
    destination: PackDataDestination,
    packPath: string,
  ) => {
    if (!packViewJson || packViewJson === "null") return;
    if (destination === "main") {
      mainWindow?.webContents.send("setPacksData", [packViewJson]);
      return;
    }

    const viewerWindow = getLiveViewerWindow();
    if (!viewerWindow) return;

    viewerWindow.webContents.send("setPacksData", [packViewJson]);
    if (!appData.isViewerReady) {
      console.log("VIEWER NOT READY, QUEUEING");
      appData.queuedViewerData = [{ packPath, data: packViewJson }];
    }
  };

  const getPackData = async (
    packPath: string,
    table?: DBTable,
    getLocs?: boolean,
    destination: PackDataDestination = "viewer",
  ) => {
    console.log(`getPackData ${packPath}`);
    // A loc is parsed by the loc reader, not the db one, so asking for it has to turn that on.
    if (table && isLocPackedFilePath(dbTableToString(table))) getLocs = true;
    const dataFolder = appData.gamesToGameFolderPaths[appData.currentGame].dataFolder;
    if (table) console.log("GETTING TABLE ", table.dbName, table.dbSubname);
    let resolvedPackPath = packPath;
    for (const vanillaPackData of gameToVanillaPacksData[appData.currentGame]) {
      const baseVanillaPackName = vanillaPackData.name;
      const basename = nodePath.win32.basename(packPath.replaceAll("/", "\\")) || nodePath.basename(packPath);
      if (packPath == baseVanillaPackName || basename == baseVanillaPackName) {
        if (!dataFolder) {
          console.log("WAIT FOR DATAFOLDER TO BE SET");
          await new Promise((resolve) => setTimeout(resolve, 1000));
          console.log("DONE WAITING FOR DATAFOLDER");
          return getPackData(packPath, table, getLocs, destination);
        }
        if (!nodePath.isAbsolute(packPath) && !nodePath.win32.isAbsolute(packPath)) {
          console.log("data folder is", dataFolder);
          resolvedPackPath = nodePath.join(dataFolder as string, baseVanillaPackName);
        }
      }
    }
    console.log("CURRENTLY READING:", packReads.reading());
    if (
      !resolvedPackPath.startsWith("memory://") &&
      !nodePath.isAbsolute(resolvedPackPath) &&
      !nodePath.win32.isAbsolute(resolvedPackPath)
    ) {
      if (!dataFolder) {
        console.log("WAIT FOR DATAFOLDER TO BE SET");
        await new Promise((resolve) => setTimeout(resolve, 1000));
        console.log("DONE WAITING FOR DATAFOLDER");
        return getPackData(packPath, table, getLocs, destination);
      }
      resolvedPackPath =
        resolvedPackPath.includes("/") || resolvedPackPath.includes("\\")
          ? nodePath.resolve(resolvedPackPath)
          : nodePath.join(dataFolder as string, resolvedPackPath);
    }
    const packedFilePath = table ? dbTableToString(table) : "";
    const requestKey = JSON.stringify([destination, resolvedPackPath, packedFilePath, Boolean(getLocs)]);
    await viewerTableRequests.run(requestKey, async () => {
      console.log(`READING ${resolvedPackPath}${packedFilePath ? `:${packedFilePath}` : ""}`);
      if (resolvedPackPath.startsWith("memory://")) {
        const virtualPack = appData.packsData.find((pack) => pack.path === resolvedPackPath);
        sendPackViewData(
          virtualPack ? getPackViewData(virtualPack, table, getLocs) : undefined,
          destination,
          resolvedPackPath,
        );
        return;
      }
      const game = appData.currentGame;
      let vanillaDbCachePath: string | undefined;
      if (table && !getLocs && canUseVanillaDbCacheForPack(resolvedPackPath)) {
        try {
          vanillaDbCachePath = await getMainVanillaDbCachePath(game);
        } catch (error) {
          console.warn("Could not prepare vanilla DB cache for pack viewer:", error);
        }
      }
      const selector = table
        ? {
            kind: "table",
            dbName: table.dbName,
            dbSubname: table.dbSubname,
            ...(table.dbFolder !== undefined ? { dbFolder: table.dbFolder } : {}),
          }
        : undefined;
      const jsonText = await getMainBackend().command(
        "pack_view",
        JSON.stringify({
          path: resolvedPackPath,
          game,
          schemaPath: getSchemaFilePath(game),
          ...(selector ? { selector } : {}),
          ...(getLocs ? { getLocs: true } : {}),
          ...(vanillaDbCachePath ? { vanillaDbCachePath } : {}),
        }),
        null,
      );
      sendPackViewData(jsonText, destination, resolvedPackPath);
    });
  };
  const getPackDataDestination = (sender: Electron.WebContents): PackDataDestination =>
    getLiveViewerWindow()?.webContents === sender ? "viewer" : "main";
  const VANILLA_FILE_SEARCH_MAX_RESULTS = 1000;

  ipcMain.on("getPackData", (event, packPath: string, table?: DBTable) => {
    void getPackData(packPath, table, undefined, getPackDataDestination(event.sender)).catch((error) =>
      console.error("Failed to load pack viewer data:", packPath, error),
    );
  });
  ipcMain.handle(
    "reloadPackForViewer",
    async (_event, packPath: string): Promise<Omit<ReloadPackForViewerResult, "packData"> & { packData?: string }> => {
      try {
        await invalidateCachedPackData(packPath);
        const game = appData.currentGame;
        const packData = await getMainBackend().command(
          "pack_view",
          JSON.stringify({ path: packPath, game, schemaPath: getSchemaFilePath(game) }),
          null,
        );
        await createMainCommands().packDiscard({ path: packPath });
        delete appData.unsavedPacksData[packPath];
        delete appData.deletedPackFilePaths[packPath];
        broadcastPackStagingState(packPath);
        return { success: true, packData };
      } catch (error) {
        console.error("Failed to reload viewer pack from disk:", error);
        return {
          success: false,
          error: error instanceof Error ? error.message : "Failed to reload pack from disk",
        };
      }
    },
  );
  ipcMain.on("getPackDataWithLocs", (event, packPath: string, table?: DBTable) => {
    void getPackData(packPath, table, true, getPackDataDestination(event.sender)).catch((error) =>
      console.error("Failed to load pack viewer loc data:", packPath, error),
    );
  });
  ipcMain.handle(
    "getVanillaPackFileTree",
    async (
      _event,
      packPath: string,
      prefix: string,
    ): Promise<{ success: boolean; children?: { path: string; isBranch: boolean }[]; error?: string }> => {
      try {
        if (!canUseVanillaDbCacheForPack(packPath)) return { success: false, error: "Not the current DB pack" };

        const game = appData.currentGame;
        const dataFolder = appData.gamesToGameFolderPaths[game]?.dataFolder;
        const indexPath = await openVanillaViewerIndex(game, dataFolder);
        if (!indexPath) return { success: true, children: [] };
        const { children } = await createMainCommands().vanillaPackIndexTreeChildrenAll({
          path: indexPath,
          prefix,
          filter: { excludeViewerTables: true, excludeBranches: ["db", "unusedtables"] },
        });
        if (appData.currentGame !== game || appData.gamesToGameFolderPaths[game]?.dataFolder !== dataFolder)
          return { success: true, children: [] };

        return {
          success: true,
          children,
        };
      } catch (error) {
        console.error("Could not load vanilla pack file tree:", error);
        return {
          success: false,
          error: error instanceof Error ? error.message : "Could not load vanilla pack file tree",
        };
      }
    },
  );
  ipcMain.handle(
    "searchVanillaPackFiles",
    async (
      _event,
      packPath: string,
      query: string,
    ): Promise<{
      success: boolean;
      filePaths?: string[];
      folderPaths?: string[];
      truncated?: boolean;
      error?: string;
    }> => {
      try {
        if (!canUseVanillaDbCacheForPack(packPath)) return { success: false, error: "Not the current DB pack" };

        const game = appData.currentGame;
        const dataFolder = appData.gamesToGameFolderPaths[game]?.dataFolder;
        const indexPath = await openVanillaViewerIndex(game, dataFolder);
        if (!indexPath) return { success: true, filePaths: [], folderPaths: [], truncated: false };
        const result = await createMainCommands().vanillaPackIndexSearch({
          path: indexPath,
          query,
          maxResults: VANILLA_FILE_SEARCH_MAX_RESULTS,
          filter: { excludeViewerTables: true },
        });
        if (appData.currentGame !== game || appData.gamesToGameFolderPaths[game]?.dataFolder !== dataFolder)
          return { success: true, filePaths: [], folderPaths: [], truncated: false };

        return {
          success: true,
          filePaths: result.filePaths,
          folderPaths: result.folderPaths,
          truncated: result.truncated,
        };
      } catch (error) {
        console.error("Could not search vanilla pack files:", error);
        return {
          success: false,
          error: error instanceof Error ? error.message : "Could not search vanilla pack files",
        };
      }
    },
  );
  const readMods = async (
    mods: Mod[],
    skipParsingTables = true,
    skipCollisionCheck = true,
    readScripts = false,
    readLocs = false,
    tablesToRead?: string[],
    filesToRead?: string[],
    emitToMainWindow = true,
  ) => {
    if (!skipParsingTables) {
      appData.packsData = appData.packsData.filter((pack) => !mods.some((mod) => mod.path == pack.path));
    }
    for (const mod of mods) {
      // Wait for a read of this mod already in flight before deciding. Skipping on it left the mod
      // out of packsData entirely when parsing was asked for, since the filter above has already
      // dropped it - a catalog built here would then be missing that mod altogether.
      if (!(await packReads.waitUntilFree(mod.path))) {
        console.log("readMods: waited too long for a read of", mod.path, "to end, reading it anyway");
      }
      if (appData.packsData.every((pack) => pack.path != mod.path)) {
        console.log("READING " + mod.name);
        if (!skipParsingTables && emitToMainWindow) mainWindow?.webContents.send("setCurrentlyReadingMod", mod.name);
        let newPack: Pack;
        try {
          newPack = await readPackRegistered(mod.path, {
            skipParsingTables,
            readScripts,
            tablesToRead,
            filesToRead,
            readLocs,
          });
        } catch (error) {
          // One pack with a bad index must not stop the rest of the scan.
          console.error("readMods: skipping unreadable pack", mod.path, error);
          if (!skipParsingTables && emitToMainWindow) mainWindow?.webContents.send("setLastModThatWasRead", mod.name);
          continue;
        }
        if (!skipParsingTables && emitToMainWindow) mainWindow?.webContents.send("setLastModThatWasRead", mod.name);
        if (appData.packsData.every((pack) => pack.path != mod.path)) {
          appendPacksData(newPack, mod, emitToMainWindow);
        }
        if (!skipCollisionCheck) {
          appendCollisions(newPack);
        }
      }
    }
    if (!skipCollisionCheck) {
      mainWindow?.webContents.send("setPackCollisions", {
        packFileCollisions: appData.compatData.packFileCollisions,
        packTableCollisions: appData.compatData.packTableCollisions,
      } as PackCollisions);
    }
  };
  let lastReadModsReceived = [];
  ipcMain.on(
    "readMods",
    async (
      event,
      mods: Mod[],
      skipCollisionCheck = true,
      canUseCustomizableCache = true,
      customizableModsHash?: string,
    ) => {
      let modsToRead = mods;
      if (canUseCustomizableCache) {
        const nativeCommands = packMetadataNative.commands();
        if (nativeCommands) {
          try {
            const current = await nativeCommands.customizableModsCacheCurrent({
              userDataPath: packMetadataNative.userDataPath(),
              paths: mods.map((mod) => mod.path),
            });
            const currentByPath = new Map(current.map((item) => [item.path, item.current]));
            modsToRead = mods.filter((mod) => currentByPath.get(mod.path) !== true);
            if (modsToRead.length === 0) {
              console.log("Skipping readMods, all are current in the customizable mods cache!");
              if (customizableModsHash !== hash(appData.customizableMods))
                mainWindow?.webContents.send("setCustomizableMods", appData.customizableMods);
              return;
            }
          } catch (error) {
            console.error("Could not check native customizable mods cache freshness:", error);
            modsToRead = mods;
          }
        } else {
          const customizableModsCache = await loadCustomizableModsCache();
          const customizableModsCachePaths = Object.keys(customizableModsCache);
          const modsNotInCustomizableCache = mods.filter((mod) => !customizableModsCachePaths.includes(mod.path));
          if (modsNotInCustomizableCache.length == 0) {
            console.log("Skipping readMods, all are already in the customizable mods cache!");
            if (customizableModsHash != hash(appData.customizableMods)) {
              console.log("Skipping setCustomizableMods in readMods, hash is the same!");
              mainWindow?.webContents.send("setCustomizableMods", appData.customizableMods);
            }
            return;
          }
          modsToRead = modsNotInCustomizableCache;
        }
      }
      if (lastReadModsReceived.length != mods.length) {
        console.log(
          "READ MODS RECEIVED",
          mods.map((mod) => mod.name),
        );
        lastReadModsReceived = [...mods];
      }
      readMods(modsToRead, skipCollisionCheck, skipCollisionCheck);
    },
  );
  /**
   * Replays every open pack to a viewer that has just come up. The renderer activates whichever pack
   * it hears about last, so the active one is sent last and the title it produces stays true.
   */
  const replayOpenPacksToViewer = (skipReadFor?: Set<string>) => {
    const activePackPath = appData.activeViewerPackPath;
    const packPathsInSendOrder = [
      ...appData.openViewerPackPaths.filter((packPath) => packPath !== activePackPath),
      ...appData.openViewerPackPaths.filter((packPath) => packPath === activePackPath),
    ];
    for (const packPath of packPathsInSendOrder) {
      if (!skipReadFor?.has(packPath)) getPackData(packPath, undefined, undefined, "viewer");
      windows.viewerWindow?.webContents.send("openModInViewer", packPath);
      windows.viewerWindow?.webContents.send("setUnsavedPacksData", packPath, appData.unsavedPacksData[packPath] ?? []);
      windows.viewerWindow?.webContents.send(
        "setDeletedPackFilePaths",
        packPath,
        appData.deletedPackFilePaths[packPath] ?? [],
      );
    }
    updateViewerTitle();
  };
  const sendQueuedDataToViewer = async () => {
    if (!appData.isViewerReady) {
      await new Promise((resolve) => setTimeout(resolve, 500));
      sendQueuedDataToViewer();
      return;
    }
    console.log("SENDING QUEUED DATA TO VIEWER");
    const queuedPackPath = appData.queuedViewerData[0]?.packPath;
    if (queuedPackPath) {
      if (!appData.openViewerPackPaths.includes(queuedPackPath)) appData.openViewerPackPaths.push(queuedPackPath);
      appData.activeViewerPackPath = queuedPackPath;
    }
    const queuedPackPaths = new Set(appData.queuedViewerData.map((queued) => queued.packPath));
    windows.viewerWindow?.webContents.send("setCurrentGameNaive", appData.currentGame);
    windows.viewerWindow?.webContents.send(
      "setPacksData",
      appData.queuedViewerData.map((queued) => queued.data),
    );
    replayOpenPacksToViewer(queuedPackPaths);
    windows.viewerWindow?.focus();
    appData.queuedViewerData = [];
  };
  ipcMain.on("viewerIsReady", async () => {
    console.log("VIEWER IS NOW READY");
    appData.isViewerReady = true;
    const schemaGame = appData.currentGame;
    await initializeAllSchemaForGame(schemaGame);
    const schemaPayload = await getSchemaPayloadForGame(schemaGame);
    if (appData.currentGame !== schemaGame) return;
    console.log("viewerIsReady appData.currentGame", schemaGame);
    if (isDev) {
      setTimeout(() => {
        windows.viewerWindow?.webContents.openDevTools({ mode: "right" });
      }, 1000);
    }
    windows.viewerWindow?.webContents.send(
      "setDBNameToDBVersions",
      schemaPayload.versions,
      schemaPayload.thatReference,
      schemaPayload.references,
    );
    windows.viewerWindow?.webContents.send("setStartArgs", appData.startArgs);
    windows.viewerWindow?.webContents.send("setCurrentLanguage", appData.currentLanguage);
    windows.viewerWindow?.webContents.send("setIsFeaturesForModdersEnabled", appData.isFeaturesForModdersEnabled);
    windows.viewerWindow?.webContents.send("setModdersPrefix", appData.moddersPrefix);
    windows.viewerWindow?.webContents.send("setRecentPackPaths", appData.recentPackPaths);
    // console.log("QUEUED DATA IS ", queuedViewerData);
    if (appData.queuedViewerData.length > 0) {
      sendQueuedDataToViewer();
    } else {
      windows.viewerWindow?.webContents.send("setCurrentGameNaive", appData.currentGame);
      replayOpenPacksToViewer();
    }
  });
  const sendQueuedDataToSkills = async () => {
    if (!appData.queuedSkillsData) {
      console.log("sendQueuedDataToSkills called but queuedSkillsData not ready");
      return;
    }
    if (!appData.areSkillsReady) {
      await new Promise((resolve) => setTimeout(resolve, 500));
      sendQueuedDataToSkills();
      return;
    }
    console.log("SENDING QUEUED DATA TO SKILLS");
    // windows.skillsWindow?.webContents.send("setCurrentGameNaive", appData.currentGame);
    windows.skillsWindow?.webContents.send("setSkillsData", appData.queuedSkillsData);
    windows.skillsWindow?.webContents.send("setIsFeaturesForModdersEnabled", appData.isFeaturesForModdersEnabled);
    windows.skillsWindow?.focus();
    appData.queuedSkillsData = undefined;
  };
  const pushSkillsDataToMainWindow = () => {
    if (!appData.queuedSkillsData) return;
    windows.mainWindow?.webContents.send("setSkillsData", appData.queuedSkillsData);
  };
  ipcMain.on("skillsAreReady", () => {
    console.log("SKILLS ARE NOW READY");
    appData.areSkillsReady = true;
    if (isDev) {
      setTimeout(() => {
        windows.skillsWindow?.webContents.openDevTools({ mode: "right" });
      }, 1000);
    }
    windows.skillsWindow?.webContents.send("setStartArgs", appData.startArgs);
    windows.skillsWindow?.webContents.send("setCurrentLanguage", appData.currentLanguage);
    windows.skillsWindow?.webContents.send("setIsFeaturesForModdersEnabled", appData.isFeaturesForModdersEnabled);
    windows.skillsWindow?.webContents.send("setModdersPrefix", appData.moddersPrefix);
    windows.skillsWindow?.webContents.send("setSkillsViewOptions", {
      isShowingSkillNodeSetNames: appData.isShowingSkillNodeSetNames,
      isShowingSkillsRankPanel: appData.isShowingSkillsRankPanel,
      isShowingSkillDbKeys: appData.isShowingSkillDbKeys,
      hideRepeatedKeyPrefixes: appData.hideRepeatedKeyPrefixes,
      isGroupingSkillSetsByCulture: appData.isGroupingSkillSetsByCulture,
      isShowingHiddenSkills: appData.isShowingHiddenSkills,
      isShowingHiddenModifiersInsideSkills: appData.isShowingHiddenModifiersInsideSkills,
      isCheckingSkillRequirements: appData.isCheckingSkillRequirements,
    } as SkillsViewOptions);
    // console.log("QUEUED DATA IS ", queuedViewerData);
    if (appData.queuedSkillsData) {
      sendQueuedDataToSkills();
    }
  });
  ipcMain.on("techTreesAreReady", () => {
    console.log("TECH TREES ARE NOW READY");
    if (isDev) {
      setTimeout(() => {
        windows.techTreesWindow?.webContents.openDevTools({ mode: "right" });
      }, 1000);
    }
    windows.techTreesWindow?.webContents.send("setStartArgs", appData.startArgs);
    windows.techTreesWindow?.webContents.send("setCurrentLanguage", appData.currentLanguage);
    windows.techTreesWindow?.webContents.send("setIsFeaturesForModdersEnabled", appData.isFeaturesForModdersEnabled);
    windows.techTreesWindow?.webContents.send("setModdersPrefix", appData.moddersPrefix);
  });
  ipcMain.on("openFolderInExplorer", (event, path: string) => {
    shell.showItemInFolder(path);
  });
  ipcMain.on("openDirectoryInExplorer", (event, path: string) => {
    void shell.openPath(path);
  });
  ipcMain.removeHandler("openDiagnosticPath");
  ipcMain.handle(
    "openDiagnosticPath",
    async (_event, target: DiagnosticPathTarget, copyPath: boolean): Promise<DiagnosticPathResult> => {
      try {
        let targetPath: string;

        if (target === "appLogFile") {
          targetPath = electronLog.transports.file.getFile().path;
        } else if (target === "appLogsFolder") {
          targetPath = nodePath.dirname(electronLog.transports.file.getFile().path);
        } else if (target === "latestGameScriptLog") {
          const gamePath = appData.gamesToGameFolderPaths[appData.currentGame].gamePath;
          if (!gamePath) {
            return { success: false, error: "The game folder is not configured." };
          }

          const latestScriptLog = await findLatestScriptLog(gamePath);
          if (!latestScriptLog) {
            return {
              success: false,
              error: `No script_log_* files were found in ${gamePath}.`,
            };
          }
          targetPath = latestScriptLog;
        } else {
          return { success: false, error: "Unknown log path target." };
        }

        if (copyPath) {
          await clipboard.writeText(targetPath);
          return { success: true, path: targetPath };
        }

        const openError = await shell.openPath(targetPath);
        if (openError) return { success: false, path: targetPath, error: openError };
        return { success: true, path: targetPath };
      } catch (error) {
        return {
          success: false,
          error: error instanceof Error ? error.message : String(error),
        };
      }
    },
  );
  const openInSteam = async (url: string) => {
    try {
      await shell.openExternal(`steam://openurl/${url}`);
    } catch (error) {
      console.error("Failed to open Steam URL:", error);
      mainWindow?.webContents.send("handleLog", `Failed to open Steam URL: ${url}`);
    }
  };
  ipcMain.on("openInSteam", (event, url: string) => {
    void openInSteam(url);
  });
  ipcMain.on("openPack", (event, path: string) => {
    shell.openPath(path);
  });
  ipcMain.on("putPathInClipboard", async (event, path: string) => {
    await clipboard.writeText(path).catch((error) => console.error("Failed to copy path:", error));
  });
  ipcMain.on("copyModToData", async (event, path: string) => {
    const dataFolder = appData.gamesToGameFolderPaths[appData.currentGame].dataFolder;
    if (!dataFolder) return;
    // The pack comes from main's own list, not from the renderer's path.
    const listedMod = findListedPack(appData.allMods, path);
    if (!listedMod) {
      reportRefusedDelete(
        "Copy to Data",
        nodePath.basename(String(path ?? "")),
        "the mod is not in the current mod list",
      );
      return;
    }
    try {
      await modFileActionsNative.commands().copy(listedMod.path, nodePath.join(dataFolder, listedMod.name));
    } catch (error) {
      reportFileOperationFailures("Copy to Data", [error]);
    }
  });
  ipcMain.removeHandler("compareModsByteForByte");
  ipcMain.handle(
    "compareModsByteForByte",
    async (
      _event,
      modPath: string,
      workshopModPath: string,
    ): Promise<{ success: boolean; identical?: boolean; error?: string }> => {
      try {
        return { success: true, identical: await compareFilesByteForByte(modPath, workshopModPath) };
      } catch (error) {
        return { success: false, error: error instanceof Error ? error.message : String(error) };
      }
    },
  );
  const checkIsModThumbnailValid = async (modThumbnailPath: string) => {
    const [thumbnailStat] =
      modThumbnailPath == "" ? [] : await modFileActionsNative.commands().statKinds([modThumbnailPath]);
    if (modThumbnailPath == "" || !statExists(thumbnailStat)) {
      mainWindow?.webContents.send("addToast", {
        type: "warning",
        messages: ["loc:missingModThumbnail"],
        startTime: Date.now(),
      } as Toast);
      return false;
    }
    if (thumbnailStat.size > 1024 * 1024) {
      mainWindow?.webContents.send("addToast", {
        type: "warning",
        messages: ["loc:thumbnailTooBig"],
        startTime: Date.now(),
      } as Toast);
      return false;
    }
    return true;
  };
  ipcMain.on("uploadMod", async (event, mod: Mod) => {
    if (!(await checkIsModThumbnailValid(mod.imgPath))) return;
    const child = fork(nodePath.join(__dirname, "sub.js"), [gameToSteamId[appData.currentGame], "upload"], {});
    child.on("message", (response: ModUploadResponseError | ModUploadResponseSuccess) => {
      console.log("upload response:", response);
      if (response && "type" in response) {
        switch (response.type) {
          case "success":
            mainWindow?.webContents.send("addToast", {
              type: "success",
              messages: ["loc:modCreated"],
              startTime: Date.now(),
            } as Toast);
            if ("needsToAcceptAgreement" in response && response.needsToAcceptAgreement) {
              mainWindow?.webContents.send("addToast", {
                type: "info",
                messages: ["loc:needsToAcceptSteamWorkshopAgreement"],
                startTime: Date.now(),
              } as Toast);
            }
            void updateMod(mod, response.workshopId, mod.tags, mod.name, true);
            break;
          case "error":
            mainWindow?.webContents.send("addToast", {
              type: "warning",
              messages: ["loc:failedUploadingMod"],
              startTime: Date.now(),
            } as Toast);
            break;
        }
      }
    });
  });
  /** The thumbnail `updateMod` may use: `""` when the renderer sent none, the listed mod's own, or a registered one. */
  const listedThumbnailPath = (listedMod: Mod, requested: unknown): string | undefined => {
    if (typeof requested !== "string") return undefined;
    if (requested === "") return "";
    const own = listedMod.imgPath;
    if (own && normalizePathForCompare(own) === normalizePathForCompare(requested)) return own;
    return isRegisteredModThumbnailPath(requested) ? requested : undefined;
  };
  const updateMod = async (
    mod: Mod,
    workshopId: string,
    tags: string[],
    modTitle?: string,
    openInSteamAfterUpdate = false,
  ) => {
    // The pack and its folder come from main's own list, not from the renderer's path.
    const listedMod = findListedPack(appData.allMods, mod?.path);
    const uploadFolderPath = listedMod && uploadFolderFor(listedMod, workshopId);
    if (!listedMod || !uploadFolderPath || !isInScannedModFolder(listedMod.path, currentDeleteRoots())) {
      reportRefusedDelete(
        "Upload folder",
        String(mod?.name ?? ""),
        "the mod is not in the current mod list or the Workshop id is not numeric",
      );
      return;
    }
    // The thumbnail is the listed mod's own (or one a scan produced), never an arbitrary path from the renderer.
    const thumbnailPath = listedThumbnailPath(listedMod, mod?.imgPath);
    if (thumbnailPath === undefined) {
      reportRefusedDelete("Upload folder", String(mod?.name ?? ""), "the thumbnail is not the mod's own thumbnail");
      return;
    }
    if (!(await checkIsModThumbnailValid(thumbnailPath))) return;

    if (appData.compressModsOnUpload && appData.currentGame === "wh3") {
      const compressionResponse = await compressPackWithAnalysis(
        listedMod.path,
        appData.isRigidModelV2CompressionEnabled,
        {
          allowNoEligible: true,
        },
      );
      if (!compressionResponse.success) {
        const message = i18n.t("compressModsOnUploadFailed", {
          mod: mod.name,
          error: compressionResponse.error || "Unknown compression error.",
        });
        console.error(message);
        mainWindow?.webContents.send("handleLog", message);
        mainWindow?.webContents.send("addToast", {
          type: "warning",
          messages: [message],
          startTime: Date.now(),
        } as Toast);
        return;
      }
    }

    const resetOutcome = await resetUploadFolder(uploadFolderPath);
    if (!resetOutcome.ok) {
      reportRefusedDelete("Upload folder", String(mod?.name ?? ""), resetOutcome.reason);
      return;
    }
    try {
      const actions = modFileActionsNative.commands();
      await actions.createDirectory(uploadFolderPath);
      await actions.hardLink(listedMod.path, nodePath.join(uploadFolderPath, listedMod.name));
      await actions.hardLink(thumbnailPath, nodePath.join(uploadFolderPath, nodePath.basename(thumbnailPath)));
    } catch (error) {
      reportFileOperationFailures("Upload folder", [error]);
      return;
    }
    const args = [
      gameToSteamId[appData.currentGame],
      "update",
      workshopId,
      uploadFolderPath,
      thumbnailPath,
      tags.join(";"),
    ];
    console.log("UPDATING MOD:", modTitle, tags);
    // return;
    if (modTitle) args.push(modTitle);
    const child = fork(nodePath.join(__dirname, "sub.js"), args, {});
    child.on("message", (response: ModUpdateResponseError | ModUpdateResponseProgress | ModUpdateResponseSuccess) => {
      console.log("update response:", response);
      if (response && "type" in response) {
        switch (response.type) {
          case "success":
            mainWindow?.webContents.send("addToast", {
              type: "success",
              messages: ["loc:modUpdated"],
              startTime: Date.now(),
            } as Toast);
            if ("needsToAcceptAgreement" in response && response.needsToAcceptAgreement) {
              mainWindow?.webContents.send("addToast", {
                type: "info",
                messages: ["loc:needsToAcceptSteamWorkshopAgreement"],
                startTime: Date.now(),
              } as Toast);
            }
            void resetUploadFolder(uploadFolderPath).catch((error) =>
              console.error("upload folder cleanup failed:", error),
            );
            if (openInSteamAfterUpdate) {
              void openInSteam(`https://steamcommunity.com/sharedfiles/filedetails/?id=${workshopId}`);
            }
            break;
          case "error":
            mainWindow?.webContents.send("addToast", {
              type: "warning",
              messages: ["loc:failedUpdatingMod"],
              startTime: Date.now(),
            } as Toast);
            if ("err" in response) {
              try {
                console.log(response.err);
              } catch (e) {
                /* empty */
              }
            }
            void resetUploadFolder(uploadFolderPath).catch((error) =>
              console.error("upload folder cleanup failed:", error),
            );
            break;
          case "progress":
            if ("progress" in response && "total" in response && response.total > 0) {
              mainWindow?.webContents.send("addToast", {
                type: "info",
                messages: [
                  "loc:uploadingMod",
                  `${Math.round((<number>response.progress / <number>response.total + Number.EPSILON) * 100)}%`,
                ],
                startTime: Date.now(),
                staticToastId: uploadFolderPath,
              } as Toast);
            }
            break;
        }
      }
      //
    });
  };
  ipcMain.on("updateMod", async (event, mod: Mod, contentMod: Mod) => {
    void updateMod(mod, contentMod.workshopId, contentMod.tags);
  });
  ipcMain.on("fakeUpdatePack", async (event, mod: Mod) => {
    try {
      const listedMod = findListedPack(appData.allMods, mod?.path);
      if (!listedMod) {
        reportRefusedDelete("Fake update", String(mod?.name ?? ""), "the mod is not in the current mod list");
        return;
      }
      await fakeUpdateModPack(listedMod);
    } catch (e) {
      console.log(e);
    }
  });
  ipcMain.on("makePackBackup", async (event, mod: Mod) => {
    try {
      const listedMod = findListedPack(appData.allMods, mod?.path);
      if (!listedMod) {
        reportRefusedDelete("Make backup", String(mod?.name ?? ""), "the mod is not in the current mod list");
        return;
      }
      const uploadFolderPath = nodePath.join(nodePath.dirname(listedMod.path), "whmm_backups");
      const backupFilePath = nodePath.join(
        uploadFolderPath,
        nodePath.parse(listedMod.name).name +
          "-" +
          format(new Date(), "dd-MM-yyyy-HH-mm") +
          nodePath.parse(listedMod.name).ext,
      );
      const actions = modFileActionsNative.commands();
      await actions.createDirectory(uploadFolderPath);
      await actions.copy(listedMod.path, backupFilePath);
    } catch (e) {
      console.log(e);
    }
  });
  ipcMain.on(
    "importSteamCollection",
    async (
      event,
      steamCollectionURL: string,
      isImmediateImport: boolean,
      doDisableOtherMods: boolean,
      isLoadOrdered: boolean,
      doCreatePreset: boolean,
      presetName: string,
      isPresetLoadOrdered: boolean,
    ) => {
      try {
        console.log("getting steamCollectionURL:", steamCollectionURL);
        const res = await fetch(steamCollectionURL);
        const cheerioObj = cheerio.load(await res.text());
        const collectionTitle = cheerioObj(".collectionHeaderContent").find(".workshopItemTitle").text();
        console.log("collection title:", collectionTitle);
        const modIds = cheerioObj(".collectionItem")
          .map((_, elem) => elem.attribs["id"].replace("sharedfile_", ""))
          .toArray();
        if (!collectionTitle) return;
        mainWindow?.webContents.send("importSteamCollectionResponse", {
          name: collectionTitle,
          modIds,
          isImmediateImport,
          doDisableOtherMods,
          isLoadOrdered,
          doCreatePreset,
          presetName,
          isPresetLoadOrdered,
        } as ImportSteamCollection);
        console.log(modIds);
      } catch (e) {
        console.log(e);
      }
    },
  );
  ipcMain.on("forceModDownload", async (event, mod: Mod) => {
    try {
      fork(nodePath.join(__dirname, "sub.js"), [gameToSteamId[appData.currentGame], "download", mod.workshopId], {});
    } catch (e) {
      console.log(e);
    }
  });
  ipcMain.on("deletePack", async (event, mod: Mod) => {
    try {
      const listed = findListedPack(appData.allMods, mod?.path);
      reportFailedDelete(
        "Delete Mod",
        await removeUserPack(listed, currentDeleteRoots()),
        nodePath.basename(String(mod?.path ?? "")),
      );
    } catch (e) {
      console.log(e);
    }
  });
  ipcMain.on("forceDownloadMods", async (event, modIds: string[]) => {
    try {
      for (const id of modIds) {
        if (!appData.waitForModIds.includes(id)) {
          appData.waitForModIds.push(id);
        }
      }
      fork(nodePath.join(__dirname, "sub.js"), [gameToSteamId[appData.currentGame], "download", modIds.join(";")], {});
    } catch (e) {
      console.log(e);
    }
  });
  const resubscribeToMods = async (modIds: string[]) => {
    await subscribeToMods(modIds);
    await new Promise((resolve) => setTimeout(resolve, 3000));
    try {
      const child = fork(
        nodePath.join(__dirname, "sub.js"),
        [gameToSteamId[appData.currentGame], "getSubscribedIds"],
        {},
      );
      child.on("message", (workshopIds: string[]) => {
        console.log("getSubscribedIds returned:", workshopIds);
        const failedToSubTo = modIds.filter((modId) => !workshopIds.includes(modId));
        console.log("failedToSubTo:", failedToSubTo);
        if (failedToSubTo.length > 0) {
          resubscribeToMods(failedToSubTo);
        }
      });
    } catch (e) {
      console.log(e);
    }
  };
  // The renderer only names the mods (workshopId); main resolves each against its own list for the current game.
  const forceResubscribeMods = (requests: { workshopId: string }[]) => {
    try {
      const game = appData.currentGame;
      const mods: Mod[] = [];
      for (const request of Array.isArray(requests) ? requests : []) {
        const listed = findListedWorkshopMod(appData.allMods, request?.workshopId, currentDeleteRoots().contentFolder);
        if (listed && !mods.some((iterMod) => iterMod.workshopId === listed.workshopId)) mods.push(listed);
        else if (!listed)
          mainWindow?.webContents.send(
            "handleLog",
            `Force resubscribe: ${request?.workshopId} is not in the current game's list, skipped`,
          );
      }
      appData.modsToResubscribeTo = mods.map((iterMod) => ({ workshopId: iterMod.workshopId, game }));
      if (mods.length === 0) return;
      const mod = mods[0];
      mainWindow?.webContents.send("addToast", {
        type: "info",
        messages: [
          "loc:resubscribing",
          mod.humanName != "" ? mod.humanName : mod.name,
          "loc:queue",
          (mods.length - 1).toString(),
        ],
        startTime: Date.now(),
      } as Toast);
      const child = fork(
        nodePath.join(__dirname, "sub.js"),
        [gameToSteamId[appData.currentGame], "unsubscribe", mod.workshopId],
        {},
      );
      child.on("message", async () => {
        await new Promise((resolve) => setTimeout(resolve, 200));
        console.log("unsubscribe finished, deleting file:", mod.path);
        try {
          await deleteWorkshopFolderChecked("Force resubscribe", mod, game);
        } catch (e) {
          /* empty */
        }
        await new Promise((resolve) => setTimeout(resolve, 200));
        if (appData.currentGame !== game) return;
        resubscribeToMods([mod.workshopId]);
      });
    } catch (e) {
      console.log(e);
    }
  };
  let activeWorkshopRepair:
    | {
        workshopIds: Set<string>;
        cancelAndGetMods: () => Mod[];
      }
    | undefined;
  ipcMain.on("repairOutdatedWorkshopMods", (event, requests: WorkshopModRepairRequest[]) => {
    const validRequests = requests.flatMap(({ mod, remoteTimestampMs }) => {
      if (!/^\d+$/.test(mod.workshopId) || !Number.isFinite(remoteTimestampMs) || remoteTimestampMs <= 0) {
        return [];
      }
      const knownWorkshopMod = appData.allMods.find(
        (knownMod) => isWorkshopMod(knownMod) && knownMod.workshopId === mod.workshopId,
      );
      return knownWorkshopMod ? [{ mod: knownWorkshopMod, remoteTimestampMs }] : [];
    });
    if (validRequests.length === 0) return;

    const workshopIds = validRequests.map(({ mod }) => mod.workshopId);
    const expectedTimestamps = validRequests
      .map(({ mod, remoteTimestampMs }) => `${mod.workshopId}:${Math.floor(remoteTimestampMs / 1000)}`)
      .join(";");
    let receivedFinalResult = false;
    let startedItems: WorkshopUpdateCheckItem[] = [];
    let didStartFallback = false;
    let repairChild: ReturnType<typeof fork> | undefined;
    let thisWorkshopRepair: typeof activeWorkshopRepair;

    const clearActiveWorkshopRepair = () => {
      if (activeWorkshopRepair === thisWorkshopRepair) activeWorkshopRepair = undefined;
    };

    const cancelAndGetMods = () => {
      const repairMods = validRequests.map(({ mod }) => mod);
      if (receivedFinalResult || didStartFallback) return repairMods;
      receivedFinalResult = true;
      didStartFallback = true;
      clearActiveWorkshopRepair();
      const items =
        startedItems.length > 0
          ? startedItems
          : validRequests.map(({ mod }): WorkshopUpdateCheckItem => ({
              workshopId: mod.workshopId,
              initialState: 0,
              finalState: 0,
              status: "requested",
              requestAccepted: true,
            }));
      mainWindow.webContents.send("workshopUpdateCheck", {
        type: "finished",
        checkedCount: validRequests.length,
        items: items.map((item) => ({
          ...item,
          status: "resubscribing" as const,
          error: "Force update cancelled by the user.",
        })),
      } satisfies WorkshopUpdateCheckMessage);
      if (repairChild) terminateSteamWorker(repairChild);
      log(`[Workshop repair] force update cancelled; resubscribing ${repairMods.length} mod(s)`);
      return repairMods;
    };

    const fallbackToResubscribe = (items: WorkshopUpdateCheckItem[], reason: string) => {
      if (didStartFallback) return;
      didStartFallback = true;
      clearActiveWorkshopRepair();
      const failedIds = new Set(items.map((item) => item.workshopId));
      const modsToResubscribe = validRequests.filter(({ mod }) => failedIds.has(mod.workshopId)).map(({ mod }) => mod);
      if (modsToResubscribe.length === 0) return;

      const resubscribingItems = items.map((item) => ({
        ...item,
        status: "resubscribing" as const,
        error: item.error || reason,
      }));
      const fallbackMessage: WorkshopUpdateCheckMessage = {
        type: "finished",
        checkedCount: validRequests.length,
        items: resubscribingItems,
      };
      mainWindow.webContents.send("workshopUpdateCheck", fallbackMessage);
      log(`[Workshop repair] force download failed for ${modsToResubscribe.length} mod(s); resubscribing`);
      forceResubscribeMods(modsToResubscribe);
    };

    try {
      repairChild = fork(
        nodePath.join(__dirname, "sub.js"),
        [gameToSteamId[appData.currentGame], "checkState", workshopIds.join(";"), expectedTimestamps, "force"],
        {},
      );
      thisWorkshopRepair = {
        workshopIds: new Set(workshopIds),
        cancelAndGetMods,
      };
      activeWorkshopRepair = thisWorkshopRepair;
      repairChild.on("message", (message: WorkshopUpdateCheckMessage) => {
        if (didStartFallback) return;
        mainWindow.webContents.send("workshopUpdateCheck", message);
        if (message.type === "started") {
          startedItems = message.items;
          log(`[Workshop repair] forcing download for ${message.items.length} mod(s)`);
          return;
        }
        if (message.type === "progress") return;

        receivedFinalResult = true;
        clearActiveWorkshopRepair();
        const failedItems = message.items.filter((item) => item.status !== "updated");
        if (failedItems.length > 0) {
          fallbackToResubscribe(failedItems, "Force download did not install the Workshop version.");
        } else {
          log(`[Workshop repair] force download updated ${message.items.length} mod(s)`);
        }
      });
      repairChild.once("error", (error) => {
        const fallbackItems =
          startedItems.length > 0
            ? startedItems
            : validRequests.map(({ mod }): WorkshopUpdateCheckItem => ({
                workshopId: mod.workshopId,
                initialState: 0,
                finalState: 0,
                status: "request-failed",
                requestAccepted: false,
                error: error.message,
              }));
        fallbackToResubscribe(fallbackItems, error.message);
      });
      repairChild.once("exit", (code, signal) => {
        if (receivedFinalResult || didStartFallback) return;
        const fallbackItems =
          startedItems.length > 0
            ? startedItems
            : validRequests.map(({ mod }): WorkshopUpdateCheckItem => ({
                workshopId: mod.workshopId,
                initialState: 0,
                finalState: 0,
                status: "request-failed",
                requestAccepted: false,
              }));
        fallbackToResubscribe(
          fallbackItems,
          `Workshop update worker exited without a result (code=${code}, signal=${signal}).`,
        );
      });
    } catch (error) {
      const fallbackItems = validRequests.map(({ mod }): WorkshopUpdateCheckItem => ({
        workshopId: mod.workshopId,
        initialState: 0,
        finalState: 0,
        status: "request-failed",
        requestAccepted: false,
        error: error instanceof Error ? error.message : String(error),
      }));
      fallbackToResubscribe(fallbackItems, "Could not start the Workshop update worker.");
    }
  });
  ipcMain.on("cancelWorkshopRepairAndResubscribeMods", (event, mods: Mod[]) => {
    const requestedWorkshopIds = new Set(mods.map((mod) => mod.workshopId));
    const shouldCancelActiveRepair = [...(activeWorkshopRepair?.workshopIds ?? [])].some((workshopId) =>
      requestedWorkshopIds.has(workshopId),
    );
    const modsToResubscribe = shouldCancelActiveRepair ? (activeWorkshopRepair?.cancelAndGetMods() ?? mods) : mods;
    forceResubscribeMods(modsToResubscribe);
  });
  ipcMain.on("forceResubscribeMods", async (event, mods: Mod[]) => {
    console.log(
      "in forceResubscribeMods, mods are:",
      mods.map((mod) => mod.name),
    );
    forceResubscribeMods(mods);
  });
  ipcMain.on("unsubscribeToMod", async (event, request: Mod) => {
    try {
      const game = appData.currentGame;
      const mod = findListedWorkshopMod(appData.allMods, request?.workshopId, currentDeleteRoots().contentFolder);
      if (!mod) {
        reportRefusedDelete(
          "Unsubscribe",
          String(request?.name ?? ""),
          "the mod is not in the current game's Workshop list",
        );
        return;
      }
      const child = fork(
        nodePath.join(__dirname, "sub.js"),
        [gameToSteamId[appData.currentGame], "unsubscribe", mod.workshopId],
        {},
      );
      child.on("message", async () => {
        await new Promise((resolve) => setTimeout(resolve, 1000));
        console.log("unsubscribe finished, deleting file:", mod.path);
        // why do we need to unsubscribe twice? who knows, but otherwise Steam unsubs AND happily downloads the mod into content after we unsub the first time
        fork(
          nodePath.join(__dirname, "sub.js"),
          [gameToSteamId[appData.currentGame], "unsubscribe", mod.workshopId],
          {},
        );
        try {
          await deleteWorkshopFolderChecked("Unsubscribe", mod, game);
        } catch (e) {
          console.log(e);
        }
      });
    } catch (e) {
      console.log(e);
    }
  });
  const subscribeToMods = async (ids: string[]) => {
    fork(nodePath.join(__dirname, "sub.js"), [gameToSteamId[appData.currentGame], "sub", ids.join(";")], {});
    await new Promise((resolve) => setTimeout(resolve, 1000));
    for (const id of ids) {
      if (!appData.waitForModIds.includes(id)) {
        appData.waitForModIds.push(id);
      }
    }
    for (const modId of ids) {
      fork(nodePath.join(__dirname, "sub.js"), [gameToSteamId[appData.currentGame], "download", modId], {});
      await new Promise((resolve) => setTimeout(resolve, 500));
    }
    await new Promise((resolve) => setTimeout(resolve, 1000));
    // fork(nodePath.join(__dirname, "sub.js"), [gameToSteamId[appData.currentGame], "justRun"], {});
    // await new Promise((resolve) => setTimeout(resolve, 500));
    mainWindow?.webContents.send("subscribedToMods", ids);
  };
  ipcMain.on("subscribeToMods", async (event, ids: string[]) => {
    await subscribeToMods(ids);
  });
  ipcMain.on("exportModsToClipboard", async (event, mods: Mod[], availableMods: Mod[]) => {
    await clipboard
      .writeText(serializeSharedModList(mods, availableMods))
      .catch((error) => console.error("Failed to copy mod data:", error));
  });
  ipcMain.on("exportModNamesToClipboard", async (event, mods: Mod[]) => {
    const sortedMods = sortByNameAndLoadOrder(mods);
    const enabledMods = sortedMods.filter((mod) => mod.isEnabled);
    const exportedMods = enabledMods
      .filter((mod) => mod.humanName != "")
      .map((mod) => mod.humanName)
      .join("\n");
    await clipboard.writeText(exportedMods).catch((error) => console.error("Failed to copy mod data:", error));
  });
  ipcMain.on("createSteamCollection", async (event, mods: Mod[]) => {
    const workshopIDs = mods.map((mod) => mod.workshopId);
    const scriptWithIDs = steamCollectionScript.replace(
      "var workshopIds = []",
      "var workshopIds = [" + workshopIDs.map((wID) => `"${wID}"`).join(",") + "]",
    );
    await clipboard.writeText(scriptWithIDs).catch((error) => console.error("Failed to copy mod data:", error));
  });
  const appendToSearchInsidePacks = async (
    mods: Mod[],
    modsIndex: number,
    packNamesAll: string[],
    searchTerm: string,
  ) => {
    if (modsIndex * 10 >= mods.length) {
      console.log("setPackSearchResults", modsIndex);
      mainWindow?.webContents.send("setPackSearchResults", Array.from(new Set(packNamesAll)));
      return;
    }

    const slicedMods = mods.slice(modsIndex * 10, modsIndex * 10 + 10);
    console.log("Searching pack batch", modsIndex, searchTerm, "num mods:", slicedMods.length);
    for (const mod of slicedMods) {
      try {
        if (await packFileContains(mod.path, searchTerm)) packNamesAll.push(mod.path);
      } catch (error) {
        console.error(`Failed to search pack ${mod.path}:`, error);
      }
    }

    await appendToSearchInsidePacks(mods, modsIndex + 1, packNamesAll, searchTerm);
  };
  ipcMain.on("searchInsidePacks", async (event, searchTerm: string, mods: Mod[]) => {
    const packNamesAll = [] as string[];
    console.log("search inside mods:", searchTerm, "num mods:", mods.length);
    await appendToSearchInsidePacks(mods, 0, packNamesAll, searchTerm);
  });
  const readTablesFromMods = async (mods: Mod[], tablesToRead: string[]) => {
    for (const mod of mods) {
      const existingPack = appData.packsData.find((pack) => pack.path == mod.path);
      let needsReRead = false;
      if (existingPack) {
        const lastChangedLocal = (await fsExtra.stat(mod.path)).mtimeMs;
        if (lastChangedLocal != existingPack.lastChangedLocal) {
          needsReRead = true;
          appData.packsData = appData.packsData.filter((pack) => pack.path != mod.path);
        }
      }
      console.log("READING FOR GAME START " + mod.name);
      let newPack: Pack | null = null;
      if (existingPack && !needsReRead) {
        console.log("existingPack.readTables", existingPack.readTables);
        console.log("tablesToRead", tablesToRead);
        if (existingPack.readTables === "all") {
          console.log("don't need to read tables for", existingPack.name, "all tables in pack are parsed");
          continue;
        }
        if (
          tablesToRead.every((tableToRead) =>
            (existingPack.readTables as string[]).some((iterTableName) => iterTableName == tableToRead),
          )
        ) {
          console.log("don't need to read tables for", existingPack.name, tablesToRead, "are parsed");
          continue;
        }
        console.log("reading from existing pack");
        newPack = await readFromExistingPack(existingPack, {
          tablesToRead,
        });
      } else {
        console.log("reading from new pack");
        try {
          newPack = await readPack(mod.path, {
            tablesToRead,
          });
        } catch (error) {
          console.error("readTablesFromMods: skipping unreadable pack", mod.path, error);
          continue;
        }
      }
      appendPacksData(newPack, mod);
    }
  };
  const getDBsForGameStartOptions = async (mods: Mod[], startGameOptions: StartGameOptions) => {
    const tablesToRead: string[] = [];
    if (startGameOptions.isMakeUnitsGeneralsEnabled) {
      tablesToRead.push("db\\units_custom_battle_permissions_tables\\");
    }
    if (startGameOptions.isRemoveUnusedMixerFactionsEnabled) {
      tablesToRead.push("db\\factions_tables\\");
    }
    if (tablesToRead.length == 0) return;
    mainWindow?.webContents.send("addToast", {
      type: "info",
      messages: ["loc:processingMods"],
      startTime: Date.now(),
    } as Toast);
    await readTablesFromMods(mods, tablesToRead);
  };
  const createGeneratedModdingPackMod = async (result: ModdingFolderPackResult): Promise<Mod> => {
    const sourceMod = result.sourceMod;
    let size = sourceMod?.size || 0;
    let lastChangedLocal = sourceMod?.lastChangedLocal;
    try {
      const stats = await fs.promises.stat(result.packPath);
      size = stats.size;
      lastChangedLocal = stats.mtimeMs;
    } catch (error) {
      console.error(`Failed to stat generated modding pack ${result.packPath}:`, error);
    }

    return {
      humanName: sourceMod?.humanName || "",
      name: result.packName,
      path: result.packPath,
      imgPath: sourceMod?.imgPath || "",
      workshopId: "",
      isEnabled: true,
      modDirectory: nodePath.dirname(result.packPath),
      isInData: false,
      isInModding: false,
      lastChanged: sourceMod?.lastChanged,
      lastChangedLocal,
      loadOrder: sourceMod?.loadOrder,
      author: sourceMod?.author || "",
      isDeleted: false,
      isMovie: sourceMod?.isMovie || false,
      hasStartpos: sourceMod?.hasStartpos,
      dependencyPacks: sourceMod?.dependencyPacks,
      reqModIdToName: sourceMod?.reqModIdToName,
      size,
      isSymbolicLink: false,
      tags: sourceMod?.tags || ["mod"],
      sourceId: WHMM_MODDING_FOLDER,
      sourceKind: "custom",
    };
  };
  ipcMain.handle(
    "executeDBDuplication",
    async (
      event,
      packPath: string,
      nodesNamesToDuplicate: string[],
      nodeNameToRef: Record<string, IViewerTreeNodeWithData>,
      nodeNameToRenameValue: Record<string, string>,
      defaultNodeNameToRenameValue: Record<string, string>,
      treeData: IViewerTreeNodeWithData,
      DBCloneSaveOptions: DBCloneSaveOptions,
    ) => {
      const webContentsId = event.sender.id;
      const cancelState = { canceled: false };
      dbDuplicationCancelStateByWebContentsId.set(webContentsId, cancelState);
      try {
        const { executeDBDuplication } = await import("./DBClone");
        const result = await executeDBDuplication(
          packPath,
          nodesNamesToDuplicate,
          nodeNameToRef,
          nodeNameToRenameValue,
          defaultNodeNameToRenameValue,
          treeData,
          DBCloneSaveOptions,
          {
            isCanceled: () => cancelState.canceled,
            report: (progress) => {
              if (event.sender.isDestroyed()) return;
              try {
                event.sender.send("setDBDuplicationProgress", progress);
              } catch (error) {
                console.log("Couldn't report DB duplication progress:", error);
              }
            },
          },
        );
        return result;
      } catch (error) {
        console.log("executeDBDuplication IPC failed:", error);
        return {
          ok: false,
          error: `DB duplication failed: ${error instanceof Error ? error.message : String(error)}`,
        } as DBCloneExecutionResult;
      } finally {
        dbDuplicationCancelStateByWebContentsId.delete(webContentsId);
      }
    },
  );
  ipcMain.on("cancelDBDuplication", (event) => {
    const cancelState = dbDuplicationCancelStateByWebContentsId.get(event.sender.id);
    if (cancelState) cancelState.canceled = true;
  });
  ipcMain.handle(
    "buildDBReferenceTree",
    async (
      event,
      packPath: string,
      currentDBTableSelection: DBTableSelection,
      deepCloneTarget: { row: number; col: number },
      existingRefs: DBCell[],
      selectedNodesByName: IViewerTreeNodeWithData[],
      existingTree?: IViewerTreeNodeWithData,
    ) => {
      return buildDBReferenceTree(
        packPath,
        currentDBTableSelection,
        deepCloneTarget,
        existingRefs,
        selectedNodesByName,
        existingTree,
      );
    },
  );
  ipcMain.handle(
    "buildDBIndirectReferences",
    async (_event, packPath: string, selectedNode: IViewerTreeNodeWithData, existingRefs: DBCell[]) =>
      buildDBIndirectReferences(packPath, selectedNode, existingRefs),
  );
  ipcMain.handle("getDBNameToDBVersions", async (event) => {
    const game = appData.currentGame;
    return schemaNative.commands() ? (await getSchemaPayloadForGame(game)).versions : DBNameToDBVersions[game];
  });
  ipcMain.handle("getDefaultTableVersions", async (event) => {
    return await getDefaultTableVersionsForGame(appData.currentGame);
  });
  /** The current game's data folder, so windows other than the main one can offer it as a default. */
  ipcMain.handle("getDataFolder", async (event) => {
    return appData.gamesToGameFolderPaths[appData.currentGame]?.dataFolder;
  });
  const logOptimizerOutcomes = ({
    mods,
    realDataPackNames,
    stagedCustomFolders,
    optimizer,
    result,
    userSkipped,
  }: {
    mods: Mod[];
    realDataPackNames: Set<string>;
    stagedCustomFolders: CustomFolderStaging | undefined;
    optimizer: WorkshopModOptimizer;
    result: { optimizerResults: WorkshopStagingOptimizerOutcome[] };
    userSkipped: boolean;
  }) => {
    for (const line of buildOptimizerLaunchLog({
      mods: mods.map((mod) => ({
        name: mod.name,
        path: mod.path,
        modDirectory: mod.modDirectory,
        sourceKind: getModSourceKind(mod),
        isInModding: mod.isInModding,
      })),
      dataPackNames: realDataPackNames,
      stagedDirectories: stagedCustomFolders?.stagedDirectories ?? new Set<string>(),
      comparableDirectory,
      recordFor: (path) => optimizer.getRecord(path),
      outcomes: result.optimizerResults,
      userSkipped,
    })) {
      console.log(line);
    }
  };
  /** Keeps the per-mod results of this launch for the "Optimizer results" window. */
  const saveOptimizerRunResults = async ({
    mods,
    realDataPackNames,
    stagedCustomFolders,
    optimizer,
    result,
    userSkipped,
  }: Parameters<typeof logOptimizerOutcomes>[0]) => {
    const report = buildOptimizerRunReport({
      game: appData.currentGame,
      mods: mods.map((mod) => ({
        name: mod.name,
        humanName: mod.humanName,
        path: mod.path,
        modDirectory: mod.modDirectory,
        sourceKind: getModSourceKind(mod),
        isInModding: mod.isInModding,
      })),
      dataPackNames: realDataPackNames,
      stagedDirectories: stagedCustomFolders?.stagedDirectories ?? new Set<string>(),
      comparableDirectory,
      recordFor: (path) => optimizer.getRecord(path),
      outcomes: result.optimizerResults,
      userSkipped,
    });
    lastOptimizerRunReport = report;
    mainWindow?.webContents.send("workshopOptimizerRunReport", report);
    try {
      await saveOptimizerRunReport(app.getPath("userData"), report);
    } catch (error) {
      console.warn("Could not save the optimizer results report:", error);
    }
  };
  /** The savings of the launch's optimized mods: one log line, and one short line under the Optimize option. */
  const reportOptimizerSummary = (outcomes: WorkshopStagingOptimizerOutcome[]) => {
    const totals = totalOptimizations(
      outcomes
        .filter((outcome) => outcome.status === "optimized" || outcome.status === "restored")
        .map((outcome) => outcome.summary),
    );
    if (!totals) return;
    const text = i18n.t("optimizerSummaryLine", {
      count: totals.mods,
      size: formatSavedBytes(totals.savedBytes),
      draws: Math.round(totals.drawCalls),
    });
    console.log(`Optimizer: ${text}`);
    lastOptimizerRunText = text;
    mainWindow?.webContents.send("workshopOptimizerLastRun", text);
  };
  const getRealDataPackNames = async (dataFolder: string): Promise<Set<string>> => {
    const names = new Set(appData.allMods.filter((mod) => mod.isInData).map((mod) => mod.name.toLowerCase()));
    const collectPackNames = async (folderPath: string) => {
      try {
        const entries = await fs.promises.readdir(folderPath, { withFileTypes: true });
        entries
          .filter((entry) => (entry.isFile() || entry.isSymbolicLink()) && entry.name.toLowerCase().endsWith(".pack"))
          .forEach((entry) => names.add(entry.name.toLowerCase()));
      } catch {
        // The configured Data folder is normally present, but a missing optional modding folder is valid.
      }
    };
    await collectPackNames(dataFolder);
    await collectPackNames(nodePath.join(dataFolder, "modding"));
    return names;
  };
  /** The optimizer cache is in use by a launch, a background job or a running game. */
  const isOptimizerCacheBusy = () =>
    !!activeWorkshopStagingRun || appData.isWH3Running || getOptimizerBackground()?.getStatus().state === "running";
  let housekeepingRunning = false;
  /**
   * Keeps the optimizer cache bounded (see `WorkshopOptimizerCache.housekeep`). Fire and forget: it never
   * blocks startup or the UI, never runs while the cache is in use, and never throws.
   */
  const runOptimizerHousekeeping = async (afterJob = false): Promise<void> => {
    if (housekeepingRunning || (!afterJob && isOptimizerCacheBusy())) return;
    const gamePath = appData.gamesToGameFolderPaths[appData.currentGame]?.gamePath;
    if (!gamePath || appData.currentGame !== "wh3" || !fs.existsSync(gamePath)) return;
    housekeepingRunning = true;
    try {
      const cache = getWorkshopOptimizerCache(gamePath);
      if (!fs.existsSync(cache.root)) return;
      const line = formatHousekeepingLine(await cache.housekeep());
      if (line) console.log(line);
    } catch (error) {
      console.warn("Optimizer cache housekeeping failed:", error);
    } finally {
      housekeepingRunning = false;
    }
  };
  initOptimizerBackground({
    afterJob: () => runOptimizerHousekeeping(true),
    getDataPackNames: getRealDataPackNames,
    sendStatus: (status) => {
      mainWindow?.webContents.send("workshopOptimizerBackgroundStatus", status);
      foregroundOptimizerStatus?.(status);
    },
    onRunReport: (report) => {
      lastOptimizerRunReport = report;
      mainWindow?.webContents.send("workshopOptimizerRunReport", report);
      saveOptimizerRunReport(app.getPath("userData"), report).catch((error) =>
        console.warn("Could not save the optimizer results report:", error),
      );
    },
  });
  // A game patch changes the packs every cached result was made against: replan when the identity of the
  // game's packs changes.
  let lastGameIdentity: string | undefined;
  const checkGameIdentity = async () => {
    try {
      const identity = await computeGameIdentity(getVanillaPackPathsInLoadOrder());
      if (lastGameIdentity !== undefined && identity !== lastGameIdentity) optimizerGameChanged();
      lastGameIdentity = identity;
    } catch {
      // The game folder may not be configured yet.
    }
  };
  void checkGameIdentity();
  void removeLegacyOptimizerCacheOnce();
  // Once, a little after startup, off the startup path.
  scheduleStartupHousekeeping(() => runOptimizerHousekeeping());
  setInterval(() => void checkGameIdentity(), 10 * 60 * 1000).unref();
  ipcMain.on(
    "startGame",
    async (
      event,
      mods: Mod[],
      areModsPresorted: boolean,
      startGameOptions: StartGameOptions,
      saveName?: string,
      requestedRunId?: string,
    ) => {
      const reportLaunchOutcome = beginGameLaunch();
      let lastLaunchErrorMessage: string | undefined;
      // Before anything is written or staged: a second launch must not rewrite the mod list under a running game.
      const alreadyRunningMessage = await checkGameNotRunning({
        isPolledRunning: () => appData.isWH3Running,
        findProcessIds: () => findGameProcessIds(gameToProcessName[appData.currentGame]),
      });
      if (alreadyRunningMessage) {
        mainWindow?.webContents.send("handleLog", alreadyRunningMessage);
        mainWindow?.webContents.send("addToast", {
          type: "warning",
          messages: [alreadyRunningMessage],
          startTime: Date.now(),
        } as Toast);
        reportLaunchOutcome({ started: false, message: alreadyRunningMessage });
        return;
      }
      const requestedWorkshopStaging =
        startGameOptions?.workshopModStagingMode === "copy" || startGameOptions?.workshopModStagingMode === "symlink";
      const runId = requestedWorkshopStaging
        ? typeof requestedRunId === "string" && requestedRunId.trim().length > 0 && requestedRunId.length <= 128
          ? requestedRunId
          : randomUUID()
        : undefined;

      if (requestedWorkshopStaging && activeWorkshopStagingRun) {
        sendWorkshopStagingProgress(event.sender, {
          runId: runId || randomUUID(),
          status: "failed",
          stage: "preparing",
          completedMods: 0,
          totalMods: 0,
          detail: "Another Workshop mod staging launch is already in progress.",
          error: "alreadyRunning",
        });
        reportLaunchOutcome({ started: false, message: "Another Workshop mod staging launch is already in progress." });
        return;
      }

      const workshopStagingRun: ActiveWorkshopStagingRun | undefined = runId
        ? {
            runId,
            senderId: event.sender.id,
            controller: new AbortController(),
            skipOptimizationController: new AbortController(),
            canceled: false,
            lastProgress: { phase: "planning", current: 0, total: 0 },
          }
        : undefined;
      if (workshopStagingRun) {
        activeWorkshopStagingRun = workshopStagingRun;
        sendWorkshopStagingProgress(event.sender, {
          runId: workshopStagingRun.runId,
          status: "running",
          stage: "preparing",
          completedMods: 0,
          totalMods: 0,
          detail: "Preparing Workshop mods…",
        });
      }

      let stagingCompleted = false;
      let stagingFailureMessage: string | undefined;
      const reportGameLaunchError = (message: string, error?: unknown, userMessage = message) => {
        lastLaunchErrorMessage = userMessage;
        console.error(message, error);
        mainWindow?.webContents.send("handleLog", message);
        mainWindow?.webContents.send("addToast", {
          type: "warning",
          messages: [userMessage],
          startTime: Date.now(),
        } as Toast);
      };
      const reportNativePatchSkip = (notice: NativePatchSkippedPackage) => {
        const message = `Native patch '${notice.packageId}' from '${notice.sourceModName || notice.sourcePackPath || "unknown mod"}' was skipped: ${notice.message}`;
        if (notice.policy === "warn")
          reportGameLaunchError(message, undefined, nativePatchUserMessage([notice], "skipped"));
        else console.log(message);
      };
      let workshopStagingResult: WorkshopStagingResult | undefined;
      let stagedGamePath: string | undefined;
      let nativePatchContributionsHandle: string | undefined;
      let nativePatchPlanHandle: string | undefined;
      let isPreparingNativePatches = false;
      let nativePatchPreparationUserMessage: string | undefined;
      let nativeHelperMayBeRunning = false;
      const cleanStagingAfterFailedLaunch = async () => {
        if (nativeHelperMayBeRunning || !workshopStagingResult || !stagedGamePath) return;
        try {
          await cleanupWorkshopModStaging(stagedGamePath);
          appData.workshopStagingCleanupPending = false;
          appData.workshopStagingCleanupGamePath = undefined;
          log(`Cleaned ${WORKSHOP_MOD_STAGING_FOLDER} after the game failed to launch.`);
        } catch (error) {
          reportWorkshopCleanupFailure(error);
        }
      };
      const reportStagingProgress = (
        progress: WorkshopStagingProgress,
        status: WorkshopModStagingProgressStatus = "running",
        overrides: Partial<WorkshopModStagingProgressEvent> = {},
      ) => {
        if (!workshopStagingRun) return;
        workshopStagingRun.lastProgress = progress;
        sendWorkshopStagingProgress(
          event.sender,
          makeWorkshopStagingProgressEvent(workshopStagingRun.runId, progress, status, overrides),
        );
      };
      const throwIfWorkshopStagingCanceled = () => {
        if (workshopStagingRun?.canceled) {
          throw new WorkshopModStagingError("CANCELED", "Workshop mod staging was canceled.");
        }
      };
      try {
        // getSkillsData(mods.filter((mod) => mod.isEnabled));
        // return;
        for (const supportedGameOption of supportedGameOptions) {
          if (!gameToSupportedGameOptions[appData.currentGame].includes(supportedGameOption)) {
            const startGameOption = supportedGameOptionToStartGameOption[supportedGameOption];
            console.log(`setting startGameOption ${startGameOption} to false`);
            startGameOptions[startGameOption] = false;
          }
        }
        const gamePath = appData.gamesToGameFolderPaths[appData.currentGame].gamePath;
        const dataFolder = appData.gamesToGameFolderPaths[appData.currentGame].dataFolder;
        if (!gamePath) return;
        if (!dataFolder) return;
        const appDataPath = app.getPath("userData");
        let sortedMods = sortByNameAndLoadOrder(mods.filter((mod) => mod.isEnabled));
        const workshopModStagingMode =
          startGameOptions.workshopModStagingMode === "copy" || startGameOptions.workshopModStagingMode === "symlink"
            ? startGameOptions.workshopModStagingMode
            : "disabled";
        const cleanUpWorkshopModStagingAfterGameExit = !!startGameOptions.cleanUpWorkshopModStagingAfterGameExit;
        // Optimizing staged mods is part of copy-mode staging for Warhammer III and implies compression.
        const optimizeWorkshopMods =
          appData.currentGame === "wh3" &&
          workshopModStagingMode === "copy" &&
          startGameOptions.optimizeWorkshopModsOnStart === true;
        if (optimizeWorkshopMods) await removeLegacyOptimizerCacheOnce();
        const optimizerCache = getWorkshopOptimizerCache(gamePath);
        const workshopOptimizer = optimizeWorkshopMods
          ? createWorkshopModOptimizer({
              cache: optimizerCache,
              dataFolder,
              loadOrder: sortedMods.map((mod) => ({
                name: mod.name,
                path: mod.path,
                workshopId: mod.workshopId,
                reqModIdToName: mod.reqModIdToName,
                dependencyPacks: mod.dependencyPacks,
              })),
              // A background job making a mod this launch needs is waited for, not restarted.
              background: getOptimizerBackground(),
              optimizerOptions: startGameOptions.workshopOptimizerOptions,
              compressRigidModels: startGameOptions.isRigidModelV2CompressionEnabled,
            })
          : undefined;
        if (optimizeWorkshopMods && !workshopOptimizer) {
          const message = i18n.t("automaticWorkshopStagingOptimizeUnavailable");
          mainWindow?.webContents.send("addToast", {
            type: "warning",
            messages: [message],
            startTime: Date.now(),
          } as Toast);
        }
        const compressWorkshopMods =
          appData.currentGame === "wh3" &&
          workshopModStagingMode === "copy" &&
          (startGameOptions.compressWorkshopModsOnStart === true || optimizeWorkshopMods);
        let realDataPackNames = new Set<string>();
        let stagedWorkshopModNames = new Set<string>();
        // Custom mod folders the optimizer stages as a whole (their working-directory line is dropped).
        let stagedCustomFolders: CustomFolderStaging | undefined;
        if (workshopModStagingMode !== "disabled") {
          throwIfWorkshopStagingCanceled();
          realDataPackNames = await getRealDataPackNames(dataFolder);
          stagedGamePath = gamePath;
          if (workshopOptimizer) {
            stagedCustomFolders = await selectCustomFolderStaging({
              mods: sortedMods.map((mod) => ({
                name: mod.name,
                path: mod.path,
                modDirectory: mod.modDirectory,
                sourceKind: getModSourceKind(mod),
                isInModding: mod.isInModding,
              })),
              dataPackNames: realDataPackNames,
              hasVisualAssets: packHasOptimizableVisuals,
              listPackNames: async (directory) => {
                try {
                  return new Set(
                    (await fs.promises.readdir(directory))
                      .filter((name) => name.toLowerCase().endsWith(".pack"))
                      .map((name) => name.toLowerCase()),
                  );
                } catch {
                  return new Set<string>();
                }
              },
            });
            for (const [directory, reason] of stagedCustomFolders.folderReasons) {
              console.log(
                `Optimizer: custom folder ${directory} is staged this launch (${reason}); its line is dropped.`,
              );
            }
          }
          const stagedCustomPaths = new Set(stagedCustomFolders?.mods.map((mod) => mod.path) ?? []);
          const background = getOptimizerBackground();
          if (workshopOptimizer) background?.setLaunchActive(true);
          try {
            workshopStagingResult = await stageWorkshopMods({
              gameFolder: gamePath,
              mode: workshopModStagingMode,
              workshopMods: sortedMods.filter((mod) => isWorkshopMod(mod) || stagedCustomPaths.has(mod.path)),
              realDataPackNames,
              canCreateSymbolicLinks: appData.canCreateSymbolicLinks,
              recreateDestination: cleanUpWorkshopModStagingAfterGameExit,
              compressMods: compressWorkshopMods,
              includeRigidModelV2:
                startGameOptions.isRigidModelV2CompressionEnabled ?? appData.isRigidModelV2CompressionEnabled,
              optimizer: workshopOptimizer,
              optimizerProfile: workshopOptimizer ? WORKSHOP_OPTIMIZER_PROFILE_ID : undefined,
              skipOptimizationSignal: workshopStagingRun?.skipOptimizationController.signal,
              signal: workshopStagingRun?.controller.signal,
              onProgress: (progress) => reportStagingProgress(progress),
            });
          } finally {
            if (workshopOptimizer) background?.setLaunchActive(false);
          }
          for (const warning of workshopOptimizer?.warnings ?? []) {
            workshopStagingResult.compressionWarnings.push(warning);
          }
          for (const outcome of workshopStagingResult.optimizerResults) {
            if (outcome.status !== "failed") continue;
            const message = i18n.t("automaticWorkshopStagingOptimizeFailed", {
              mod: outcome.name,
              error: outcome.message ?? "",
            });
            mainWindow?.webContents.send("handleLog", message);
            mainWindow?.webContents.send("addToast", {
              type: "warning",
              messages: [message],
              startTime: Date.now(),
            } as Toast);
          }
          optimizerCache.unpinAll();
          if (workshopOptimizer) {
            await optimizerCache.evict().catch((error) => console.warn("Optimizer cache eviction failed:", error));
          }
          if (workshopOptimizer) {
            const optimizerLogInput = {
              mods: sortedMods,
              realDataPackNames,
              stagedCustomFolders,
              optimizer: workshopOptimizer,
              result: workshopStagingResult,
              userSkipped: workshopStagingRun?.skipOptimizationController.signal.aborted === true,
            };
            logOptimizerOutcomes(optimizerLogInput);
            await saveOptimizerRunResults(optimizerLogInput);
            reportOptimizerSummary(workshopStagingResult.optimizerResults);
          } else if (startGameOptions.optimizeWorkshopModsOnStart === true) {
            console.log(
              `Optimizer: not run (${
                appData.currentGame !== "wh3"
                  ? "only available for Warhammer III"
                  : workshopModStagingMode !== "copy"
                    ? `${workshopModStagingMode === "symlink" ? "symlink" : "staging off"} mode, copy mode is required`
                    : "the optimizer is unavailable"
              }).`,
            );
          }
          stagingCompleted = true;
          reportStagingProgress(
            {
              phase: "completed",
              current: workshopStagingResult.entries.length,
              total: workshopStagingResult.entries.length,
              message: "Workshop mods ready",
            },
            "complete",
            { stage: "complete", percent: 100, detail: "Workshop mods ready" },
          );
          if (activeWorkshopStagingRun === workshopStagingRun) activeWorkshopStagingRun = undefined;
          if (workshopOptimizer) setTimeout(() => void runOptimizerHousekeeping(), 2000).unref();
          stagedWorkshopModNames = new Set(workshopStagingResult.stagedModNames.map((name) => name.toLowerCase()));
          log(
            `Prepared ${stagedWorkshopModNames.size} Workshop mod(s) in ${workshopStagingResult.destinationPath}; ` +
              `${workshopStagingResult.changedEntries.length} changed entr${
                workshopStagingResult.changedEntries.length === 1 ? "y" : "ies"
              }.`,
          );
          for (const warning of workshopStagingResult.compressionWarnings) {
            const localizedWarning = i18n.t("automaticWorkshopStagingWarning", { warning });
            console.warn(localizedWarning);
            mainWindow?.webContents.send("handleLog", localizedWarning);
            mainWindow?.webContents.send("addToast", {
              type: "warning",
              messages: [localizedWarning],
              startTime: Date.now(),
            } as Toast);
          }
        }
        const moddingFolderPacks = await createModdingFolderPacks(
          nodePath.join(dataFolder, "modding"),
          nodePath.join(gamePath, WHMM_MODDING_FOLDER),
          sortedMods,
          readPack,
          writePack,
          () => getSchemaForGame(appData.currentGame),
        );
        if (moddingFolderPacks.length > 0) {
          const generatedModdingPacks = await Promise.all(
            moddingFolderPacks.map((result) => createGeneratedModdingPackMod(result)),
          );
          for (const result of moddingFolderPacks) {
            if (!result.sourceMod || result.sourceMod.path === result.packPath) continue;

            const sourcePath = result.sourceMod.path;
            const generatedPath = result.packPath;
            const packDataOverwrites = startGameOptions.packDataOverwrites;
            if (packDataOverwrites[sourcePath] && !packDataOverwrites[generatedPath]) {
              packDataOverwrites[generatedPath] = packDataOverwrites[sourcePath];
            }
            delete packDataOverwrites[sourcePath];

            const userFlowOptions = startGameOptions.userFlowOptions;
            if (userFlowOptions[sourcePath] && !userFlowOptions[generatedPath]) {
              userFlowOptions[generatedPath] = userFlowOptions[sourcePath];
            }
            delete userFlowOptions[sourcePath];
          }
          sortedMods = replaceEnabledModsWithGeneratedPacks(sortedMods, generatedModdingPacks);
          console.log(
            `Generated ${generatedModdingPacks.length} pack(s) from Data/modding in ${nodePath.join(
              gamePath,
              WHMM_MODDING_FOLDER,
            )}`,
          );
        }
        const linuxBit = process.platform === "linux" ? "Z:" : "";
        const vanillaPacks = [];
        for (const vanillaPackData of gameToVanillaPacksData[appData.currentGame]) {
          const baseVanillaPackName = vanillaPackData.name;
          const dataMod: Mod = {
            humanName: "",
            name: baseVanillaPackName,
            path: nodePath.join(dataFolder as string, baseVanillaPackName),
            imgPath: "",
            workshopId: "",
            isEnabled: true,
            modDirectory: `${dataFolder}`,
            isInData: true,
            lastChanged: undefined,
            loadOrder: undefined,
            author: "",
            isDeleted: false,
            isMovie: false,
            size: 0,
            isSymbolicLink: false,
            tags: ["mod"],
          };
          vanillaPacks.push(dataMod);
        }
        const extraModListLines: LaunchModList["extras"] = [];
        let startGameTempPackPath: string | undefined;
        if (
          startGameOptions.isMakeUnitsGeneralsEnabled ||
          startGameOptions.isScriptLoggingEnabled ||
          startGameOptions.isSkipIntroMoviesEnabled ||
          startGameOptions.isAutoStartCustomBattleEnabled ||
          startGameOptions.isAutoStartNewCampaignEnabled ||
          startGameOptions.isRemoveUnusedMixerFactionsEnabled ||
          startGameOptions.isLuaSocketEnabled
        ) {
          let luaSocketLoader: string | undefined;
          if (startGameOptions.isLuaSocketEnabled) {
            try {
              const dllPath = ensureLuaSocketDll(appDataPath, luaSocketDllResourcePath());
              luaSocketLoader = luaSocketLoaderScript(dllPath);
            } catch (e) {
              const message = `LuaSocket could not be prepared: ${e instanceof Error ? e.message : String(e)}`;
              reportGameLaunchError(message, e);
              throw new Error(message);
            }
          }
          log("making temp dir");
          await fs.mkdirSync(nodePath.join(appDataPath, "tempPacks"), { recursive: true });
          log("getting start game dbs");
          await getDBsForGameStartOptions(sortedMods.concat(vanillaPacks), startGameOptions);
          const packsWithTables = appData.packsData.filter(
            (pack) => pack.readTables === "all" || pack.readTables.length > 0,
          );
          console.log(
            `before start: ${appData.packsData.length} packs loaded, ${packsWithTables.length} with parsed tables`,
          );
          const tempPackName = "!!!!out.pack";
          const tempPackPath = nodePath.join(appDataPath, "tempPacks", tempPackName);
          const mixerStartpos = startGameOptions.isRemoveUnusedMixerFactionsEnabled
            ? await getTrimmedMixerStartpos({
                sortedMods,
                vanillaMods: vanillaPacks,
                packsData: appData.packsData,
                userDataPath: appDataPath,
                notify: (message, type = "info") =>
                  mainWindow?.webContents.send("addToast", {
                    type,
                    messages: [message],
                    startTime: Date.now(),
                  } as Toast),
              })
            : undefined;
          log("writing start game pack");
          const enabledModsForPack = sortedMods.concat(vanillaPacks);
          const optionPackOutcome = await writeLaunchOptionPack({
            checkLock: () => tryOpenFile(tempPackPath),
            write: () =>
              writeStartGamePack(
                appData.packsData,
                tempPackPath,
                enabledModsForPack,
                startGameOptions,
                mixerStartpos,
                luaSocketLoader,
              ),
            terminateGame: terminateCurrentGame,
            notifyRetry: (message) =>
              mainWindow?.webContents.send("addToast", {
                type: "info",
                messages: [message],
                startTime: Date.now(),
              } as Toast),
            reportError: (message, error) => reportGameLaunchError(message, error),
          });
          if (optionPackOutcome === "written") {
            log("done writing temp pack");
            startGameTempPackPath = tempPackPath;
            extraModListLines.push(
              { kind: "directory", path: linuxBit + nodePath.join(appDataPath, "tempPacks") },
              { kind: "mod", name: tempPackName },
            );
          } else if (optionPackOutcome === "nothing-to-write") {
            log("nothing to write in temp pack, leaving it out of the mod list");
          } else {
            log("gave up trying to write temp pack");
          }
        }
        const enabledModsWithOverwrites = sortedMods.filter(
          (iterMod) => startGameOptions.packDataOverwrites[iterMod.path],
        );
        let enabledModsToLoad = sortedMods.filter((iterMod) => !startGameOptions.packDataOverwrites[iterMod.path]);
        console.log("enabledModsWithOverwrites:", enabledModsWithOverwrites);
        const overwriteModEntries: Array<{ sourcePath: string; name: string }> = [];
        /** Mods with overwrites whose targeted tables were all gone: no overwrite pack, the original loads. */
        const modsWithoutOverwritePack = new Set<string>();
        let overwritesDirPath: string | undefined;
        /** Original pack path -> the overwrite copy a flow should read in its place. */
        const packPathSubstitutes = new Map<string, string>();
        /** Packs a flow wrote a whole replacement for; the original must not be loaded alongside it. */
        const replacedPackPaths = new Set<string>();
        if (enabledModsWithOverwrites.length > 0) {
          overwritesDirPath = nodePath.join(
            appData.gamesToGameFolderPaths[appData.currentGame].gamePath as string,
            "/whmm_overwrites/",
          );
          // Reads every targeted table first; creates the folder and packs only if none is partly read or undecodable.
          const overwriteResult = await prepareLaunchOverwritePacks(
            enabledModsWithOverwrites,
            startGameOptions.packDataOverwrites,
            overwritesDirPath,
          );
          if ("message" in overwriteResult) {
            reportGameLaunchError(overwriteResult.message);
            await cleanStagingAfterFailedLaunch();
            return;
          }
          for (const warning of overwriteResult.warnings) {
            console.warn(warning);
            mainWindow?.webContents.send("addToast", {
              type: "warning",
              messages: [warning],
              startTime: Date.now(),
            } as Toast);
          }
          // A mod whose targeted tables are all gone got no overwrite pack: it loads as the original mod.
          const overwrittenPaths = new Set(overwriteResult.packs.map((pack) => pack.sourcePath));
          for (const iterMod of enabledModsWithOverwrites) {
            if (!overwrittenPaths.has(iterMod.path)) modsWithoutOverwritePack.add(iterMod.path);
          }
          enabledModsToLoad = sortedMods.filter(
            (iterMod) =>
              !startGameOptions.packDataOverwrites[iterMod.path] || modsWithoutOverwritePack.has(iterMod.path),
          );
          extraModListLines.push({ kind: "directory", path: linuxBit + overwritesDirPath });
          for (const pack of overwriteResult.packs) {
            // Held back rather than appended, because a flow may still replace this pack outright -
            // and that decision is only known once flows have run, further down.
            overwriteModEntries.push({ sourcePath: pack.sourcePath, name: pack.name });
            // Flows must read this copy, not the original, or they would work from data the user
            // has already edited away.
            packPathSubstitutes.set(pack.sourcePath, pack.targetPath);
          }
        }
        console.log("userFlowOptions:", startGameOptions.userFlowOptions);
        const whmmFlowsPath = nodePath.join(gamePath as string, "whmm_flows");
        let createdFlowPacks: string[] = [];
        const runtimeNativePatchContributions: NativePatchFlowRuntimeContribution[] = [];
        const { runLaunchFlows } = await import("./utility/flowsNative");
        const nativePatchLaunch = appData.currentGame === "wh3" && !!nativePatchesNative.commands();
        let nativeFlows;
        try {
          nativeFlows = await runLaunchFlows({
            mods: sortedMods,
            gamePath,
            dataFolder,
            userDataPath: app.getPath("userData"),
            appVersion: app.getVersion(),
            legacyVanillaNames: gameToVanillaPacksData[appData.currentGame].map((pack) => pack.name),
            userFlowOptions: startGameOptions.userFlowOptions,
            packDataOverwrites: startGameOptions.packDataOverwrites,
            packPathSubstitutes,
            nativePatchContributionsAsHandle: nativePatchLaunch,
            onProgress: ({ message, modName, completed, total }) => {
              if (message) {
                mainWindow?.webContents.send("addToast", {
                  type: "info",
                  messages: [message],
                  startTime: Date.now(),
                } as Toast);
              }
              if (modName) console.log(`Executing flows for pack: ${modName} (${completed + 1}/${total})`);
            },
          });
        } catch (error) {
          reportGameLaunchError(error instanceof Error ? error.message : String(error), error);
          await cleanStagingAfterFailedLaunch();
          return;
        }
        if (nativeFlows) {
          nativePatchContributionsHandle = nativeFlows.nativePatchContributionsHandle;
          if (nativeFlows.launchError) {
            if (nativeFlows.launchError.startsWith("Native Patch flow failed: ")) {
              isPreparingNativePatches = true;
              throw new Error(nativeFlows.launchError);
            }
            reportGameLaunchError(nativeFlows.launchError);
            await cleanStagingAfterFailedLaunch();
            return;
          }
          createdFlowPacks = nativeFlows.createdFlowPacks;
          for (const replacedPath of nativeFlows.replacedPackPaths) replacedPackPaths.add(replacedPath);
          runtimeNativePatchContributions.push(...nativeFlows.nativePatchContributions);
          if (nativeFlows.notices.length > 0) {
            console.warn("Flow launch notices:", nativeFlows.notices);
            mainWindow?.webContents.send("addToast", {
              type: "warning",
              messages: nativeFlows.notices,
              startTime: Date.now(),
            } as Toast);
          }
        } else {
          const flowExecutionSignatureHash = await buildFlowExecutionSignature(
            sortedMods,
            startGameOptions,
            dataFolder,
          );
          let shouldExecuteFlows = true;
          let enabledModsWithFlows: Mod[] = [];
          let flowExecutionHadErrors = false;
          if (flowExecutionSignatureHash) {
            const flowCache = await loadFlowExecutionCache();
            const cachedEntry = flowCache.byGame[appData.currentGame];
            if (
              cachedEntry &&
              cachedEntry.signatureHash === flowExecutionSignatureHash &&
              !cachedEntry.hasRuntimeNativePatchContributions
            ) {
              if (cachedEntry.modsWithFlows.length === 0) {
                shouldExecuteFlows = false;
                console.log("Flow execution cache hit: no flow mods found in previous launch.");
              } else {
                if (!fsExtra.existsSync(whmmFlowsPath)) {
                  fsExtra.mkdirSync(whmmFlowsPath, { recursive: true });
                }
                const cachedOutputs = checkCachedFlowOutputs(whmmFlowsPath, cachedEntry.createdFlowPackFiles);
                if (cachedOutputs.reusable) {
                  shouldExecuteFlows = false;
                  createdFlowPacks = cachedOutputs.packPaths;
                  enabledModsWithFlows = sortedMods.filter((mod) =>
                    cachedEntry.modsWithFlows.some((cachedMod) => cachedMod.path === mod.path),
                  );
                  for (const replacedPath of cachedEntry.replacedPackPaths ?? []) {
                    replacedPackPaths.add(replacedPath);
                  }
                  mainWindow?.webContents.send("addToast", {
                    type: "info",
                    messages: ["Using cached flow output..."],
                    startTime: Date.now(),
                  } as Toast);
                  console.log(
                    `Flow execution cache hit: reusing ${createdFlowPacks.length} cached flow pack(s).`,
                    createdFlowPacks,
                  );
                } else {
                  console.log(
                    `Flow execution cache miss: cached flow pack(s) ${cachedOutputs.reason}:`,
                    cachedOutputs.fileNames,
                  );
                }
              }
            } else {
              console.log(
                "Flow execution cache miss: signature changed, runtime contributions need rebuilding, or no prior entry.",
              );
            }
          } else {
            console.log("Flow execution cache unavailable: failed to build signature, executing flows normally.");
          }
          if (shouldExecuteFlows) {
            // Only packs that ship flows need reading; the cached header scan says which ones do.
            // This covers every pack userFlowOptions can name, since those are enabled mods too.
            const packPathsToRead = sortedMods
              .map((mod) => mod.path)
              .filter((packPath) => {
                const pack = appData.packsData.find((packData) => packData.path == packPath);
                return !pack || pack.packedFiles.length == 0;
              });
            await forEachWithConcurrency(packPathsToRead, 4, async (packPath) => {
              let mayHaveFlows = true;
              try {
                mayHaveFlows = (await readPackHeaderCached(packPath)).hasFlows !== false;
              } catch {
                // fall back to a full read
              }
              if (mayHaveFlows) await readModsByPath([packPath], { readFlows: true, skipParsingTables: true });
            });
            void savePackHeaderCache();
            // Execute flows for enabled mods
            enabledModsWithFlows = sortedMods.filter((iterMod) => {
              const pack = appData.packsData.find((packData) => packData.path == iterMod.path);
              return !!pack?.packedFiles.some((file) => isPackedFlowName(file.name));
            });
            if (enabledModsWithFlows.length > 0) {
              console.log(`Found ${enabledModsWithFlows.length} mods with flows to execute`);
              // Clear whmm_flows directory
              try {
                if (fsExtra.existsSync(whmmFlowsPath)) {
                  console.log(`Clearing files in whmm_flows directory: ${whmmFlowsPath}`);
                  const entries = fsExtra.readdirSync(whmmFlowsPath);
                  for (const entry of entries) {
                    fsExtra.removeSync(nodePath.join(whmmFlowsPath, entry));
                  }
                  console.log("Successfully cleared whmm_flows contents");
                }
              } catch (error) {
                console.log(`Error clearing whmm_flows: ${error instanceof Error ? error.message : "Unknown error"}`);
              }
              // Create whmm_flows directory
              if (!fsExtra.existsSync(whmmFlowsPath)) {
                fsExtra.mkdirSync(whmmFlowsPath, { recursive: true });
              }
              // Get the overwrite directory path if it exists
              const mergedDirPath = nodePath.join(
                appData.gamesToGameFolderPaths[appData.currentGame].gamePath as string,
                "/whmm_overwrites/",
              );
              mainWindow?.webContents.send("addToast", {
                type: "info",
                messages: ["Processing flows..."],
                startTime: Date.now(),
              } as Toast);
              // Reset counter tracking once at the start of game launch
              // This ensures counters are maintained across all flows in all packs
              const { resetCounterTracking } = await import("./nodeExecutor");
              resetCounterTracking();
              console.log("Reset counter tracking for game launch - counters will be maintained across all flows");
              const allFlowOutcomes: FlowOutcome[] = [];
              const flowRefusalNotices: string[] = [];
              for (const pack of enabledModsWithFlows) {
                // Check if this pack has overwrites - if so, use the overwritten pack
                const hasOverwrites = enabledModsWithOverwrites.some(
                  (overwritePack) => overwritePack.path === pack.path && !modsWithoutOverwritePack.has(pack.path),
                );
                const packPathToUse = hasOverwrites ? nodePath.join(mergedDirPath, pack.name) : pack.path;
                const sourcePackForFlowExecution = hasOverwrites
                  ? undefined
                  : appData.packsData.find((packData) => packData.path === pack.path);
                console.log(
                  `Executing flows for pack: ${pack.name} (using ${hasOverwrites ? "overwritten" : "original"} pack)`,
                );
                const {
                  createdPackPaths,
                  hadErrors,
                  nativePatchFlowError,
                  nativePatchContributions,
                  flowOutcomes,
                  notices: refusalNotices,
                } = await executeFlowsForPack(
                  packPathToUse,
                  "", // No target path needed
                  startGameOptions.userFlowOptions,
                  pack.name,
                  sourcePackForFlowExecution,
                  packPathSubstitutes,
                );
                createdFlowPacks.push(...createdPackPaths);
                runtimeNativePatchContributions.push(...nativePatchContributions);
                allFlowOutcomes.push(...flowOutcomes);
                flowRefusalNotices.push(...refusalNotices);
                flowExecutionHadErrors = flowExecutionHadErrors || hadErrors;
                if (nativePatchFlowError) {
                  isPreparingNativePatches = true;
                  throw new Error(`Native Patch flow failed: ${nativePatchFlowError}`);
                }
              }
              // Which outputs may load and which originals are dropped is decided across ALL flows and mods:
              // a failed flow (e.g. a save refused for partial data) withholds the replacements it may have made incomplete.
              const flowOutputs = finalizeFlowLaunchOutputs(createdFlowPacks, allFlowOutcomes, flowRefusalNotices);
              if (flowOutputs.error) {
                // A withheld output could not be moved out of whmm_flows and flow packs load, so the game
                // could pick the incomplete file up: stop before the cache, the mod list or anything else.
                reportGameLaunchError(flowOutputs.error);
                await cleanStagingAfterFailedLaunch();
                return;
              }
              createdFlowPacks = flowOutputs.createdFlowPacks;
              for (const replacedPath of flowOutputs.replacedPackPaths) replacedPackPaths.add(replacedPath);
              if (flowOutputs.notices.length > 0) {
                console.warn("Flow launch notices:", flowOutputs.notices);
                // A warning only: the launch goes on, so this is not a launch error.
                mainWindow?.webContents.send("addToast", {
                  type: "warning",
                  messages: flowOutputs.notices,
                  startTime: Date.now(),
                } as Toast);
              }
              console.log(`Created ${createdFlowPacks.length} pack(s) from flows:`, createdFlowPacks);
            }
            if (flowExecutionSignatureHash) {
              const flowCache = await loadFlowExecutionCache();
              if (enabledModsWithFlows.length === 0) {
                flowCache.byGame[appData.currentGame] = {
                  signatureHash: flowExecutionSignatureHash,
                  createdAt: Date.now(),
                  modsWithFlows: [],
                  createdFlowPackFiles: [],
                };
                await saveFlowExecutionCache();
              } else if (!flowExecutionHadErrors) {
                // Stamped after every flow write and move; if that fails the old entry goes too.
                const stored = storeFlowCacheEntry(
                  flowCache.byGame,
                  appData.currentGame,
                  {
                    signatureHash: flowExecutionSignatureHash,
                    createdAt: Date.now(),
                    modsWithFlows: enabledModsWithFlows.map((mod) => ({
                      path: mod.path,
                      name: mod.name,
                    })),
                    replacedPackPaths: [...replacedPackPaths],
                    hasRuntimeNativePatchContributions: runtimeNativePatchContributions.length > 0,
                  },
                  whmmFlowsPath,
                  createdFlowPacks,
                );
                if (!stored) console.log("Flow execution cache entry removed: a flow output could not be stamped.");
                await saveFlowExecutionCache();
              } else {
                console.log("Skipping flow execution cache update because at least one flow failed.");
              }
            }
          }
        }
        // A flow that copied a pack wholesale wrote a replacement for it, so the original is dropped
        // from the mod list - loading both would put the files the flow removed back in.
        if (replacedPackPaths.size > 0) console.log("Packs replaced by flow output:", [...replacedPackPaths]);
        const afterReplacements = applyFlowReplacements(enabledModsToLoad, overwriteModEntries, replacedPackPaths);
        enabledModsToLoad = afterReplacements.mods;
        for (const overwriteEntry of afterReplacements.overwriteEntries) {
          extraModListLines.push({ kind: "mod", name: overwriteEntry.name });
        }
        // Add flow packs to the mod list
        if (createdFlowPacks.length > 0) {
          extraModListLines.push({ kind: "directory", path: linuxBit + whmmFlowsPath });
          for (const flowPackPath of createdFlowPacks) {
            const packFileName = nodePath.basename(flowPackPath);
            extraModListLines.push({ kind: "mod", name: packFileName });
            console.log(`Added flow pack to mod list: ${packFileName}`);
          }
        }
        const workingDirectoryLines = buildWorkshopStagingWorkingDirectoryLines({
          dataFolder: dataFolder as string,
          destinationPath:
            workshopStagingResult?.destinationPath || nodePath.join(gamePath, WORKSHOP_MOD_STAGING_FOLDER),
          stagedModNames: stagedWorkshopModNames,
          realDataPackNames,
          pathPrefix: linuxBit,
          stagedDirectories: stagedCustomFolders?.stagedDirectories,
          mods: enabledModsToLoad.map((mod) => ({
            name: mod.name,
            modDirectory: mod.modDirectory,
            isInModding: mod.isInModding,
            isWorkshop: isWorkshopMod(mod),
          })),
        });
        const modList: LaunchModList = {
          workingDirectoryLines,
          modNames: enabledModsToLoad.map((mod) => mod.name),
          extras: extraModListLines,
        };
        try {
          const blockedMod = await stageLaunchModdingPacks(dataFolder, enabledModsToLoad);
          if (blockedMod) {
            mainWindow?.webContents.send("addToast", {
              type: "warning",
              messages: [`Mod ${blockedMod.name} in modding is older than the one in data!`],
              startTime: Date.now(),
            } as Toast);
            throw new Error(`Mod ${blockedMod.path} is older than the one in data, user needs to resolve this!`);
          }
        } catch (e) {
          console.error(e);
          await cleanStagingAfterFailedLaunch();
          return;
        }
        const fileNameWithModList = await writeModListFile(gamePath, modList, appData.currentGame, log);
        const gameExecutablePath = nodePath.join(gamePath, gameToProcessName[appData.currentGame]);
        if (!fs.existsSync(gameExecutablePath)) {
          reportGameLaunchError(`Game executable not found: ${gameExecutablePath}`);
          await cleanStagingAfterFailedLaunch();
          return;
        }

        const launchPlan = resolveGameLaunchPlan({
          gameExecutablePath,
          steamId: gameToSteamId[appData.currentGame],
          modListFileName: fileNameWithModList,
          saveName,
        });
        const launchNormally = async () =>
          launchPlan.kind === "error"
            ? { started: false as const, message: launchPlan.message }
            : launchGame(launchPlan.candidates, gamePath);
        // Create steam_appid.txt for Attila
        if (appData.currentGame === "attila" || appData.currentGame === "rome2" || appData.currentGame == "shogun2") {
          const steamAppIdPath = nodePath.join(
            appData.gamesToGameFolderPaths[appData.currentGame].gamePath as string,
            "steam_appid.txt",
          );
          const steamId = gameToSteamId[appData.currentGame];
          await writeSteamAppIdFile(steamAppIdPath, steamId, writeSteamAppIdText, (message) => {
            mainWindow?.webContents.send("handleLog", message);
            mainWindow?.webContents.send("addToast", {
              type: "warning",
              messages: [message],
              startTime: Date.now(),
            } as Toast);
          });
        }
        mainWindow?.webContents.send("handleLog", "starting game:");
        for (const candidate of launchPlan.kind === "launch" ? launchPlan.candidates : []) {
          const description = [candidate.command, ...candidate.args].map((arg) => JSON.stringify(arg)).join(" ");
          console.log("Game launch candidate:", description);
          mainWindow?.webContents.send("handleLog", description);
        }

        let launchFailureMessage: string | undefined;
        let launchFailureUserMessage: string | undefined;
        let launched = false;
        if (appData.currentGame === "wh3") {
          isPreparingNativePatches = true;
          const modPackPaths = enabledModsToLoad.map((mod) => {
            if (stagedWorkshopModNames.has(mod.name.toLowerCase()) && workshopStagingResult) {
              return nodePath.join(workshopStagingResult.destinationPath, mod.name);
            }
            if (
              (isWorkshopMod(mod) ||
                stagedCustomFolders?.stagedDirectories.has(comparableDirectory(mod.modDirectory))) &&
              [...realDataPackNames].some((name) => name.toLowerCase() === mod.name.toLowerCase())
            ) {
              return nodePath.join(dataFolder, mod.name);
            }
            return mod.isInModding ? nodePath.join(dataFolder, mod.name) : mod.path;
          });
          const overwritePackPaths = overwriteModEntries
            .filter((entry) => !replacedPackPaths.has(entry.sourcePath))
            .map((entry) => (overwritesDirPath ? nodePath.join(overwritesDirPath, entry.name) : undefined))
            .filter((path): path is string => Boolean(path));
          const enabledPackPaths = [
            ...modPackPaths,
            ...(startGameTempPackPath ? [startGameTempPackPath] : []),
            ...overwritePackPaths,
            ...createdFlowPacks,
          ].filter((packPath) => nodePath.extname(packPath).toLowerCase() === ".pack");
          const pathIdentity = (packPath: string) => {
            const resolved = nodePath.resolve(packPath);
            return process.platform === "win32" ? resolved.toLowerCase() : resolved;
          };
          const modNamesByPath = new Map(
            modPackPaths.map((packPath, index) => [pathIdentity(packPath), getModSortName(enabledModsToLoad[index])]),
          );
          const modNamesByFileName = new Map(mods.map((mod) => [mod.name.toLowerCase(), getModSortName(mod)]));
          if (nativePatchLaunch) {
            const sourcePathsByPack = new Map<string, string[]>();
            const addSourcePaths = (packPath: string, ...paths: string[]) => {
              const key = pathIdentity(packPath);
              sourcePathsByPack.set(key, [...(sourcePathsByPack.get(key) ?? []), ...paths]);
            };
            for (const [index, packPath] of modPackPaths.entries()) {
              addSourcePaths(packPath, enabledModsToLoad[index].path);
            }
            for (const entry of afterReplacements.overwriteEntries) {
              if (!overwritesDirPath) continue;
              const substitute = packPathSubstitutes.get(entry.sourcePath);
              addSourcePaths(
                nodePath.join(overwritesDirPath, entry.name),
                entry.sourcePath,
                ...(substitute ? [substitute] : []),
              );
            }
            const packs = enabledPackPaths.map((packPath, priority) => ({
              path: packPath,
              priority,
              displayName:
                modNamesByPath.get(pathIdentity(packPath)) ??
                modNamesByFileName.get(nodePath.basename(packPath).toLowerCase()),
              sourcePaths: sourcePathsByPack.get(pathIdentity(packPath)),
            }));
            const vanillaPaths = getVanillaPackPathsInLoadOrder().filter(
              (packPath) => nodePath.extname(packPath).toLowerCase() === ".pack",
            );
            const patchIdentity = (identity: InspectIdentity) => ({
              packageId: identity.packageId,
              packageName: identity.packageName ?? undefined,
              sourcePackPath: identity.sourcePackPath ?? undefined,
              sourceModName: identity.sourceModName ?? undefined,
            });
            const events = {
              onSkipped: (notice: NativePatchesSkipped) => {
                if (notice.userMessage) {
                  reportGameLaunchError(notice.logMessage, undefined, notice.userMessage);
                } else {
                  console.log(notice.logMessage);
                }
              },
              onAttempt: ({ command, args }: NativePatchesAttempt) => {
                const description = [command, ...args].map((arg) => JSON.stringify(arg)).join(" ");
                console.log("Native patch helper launch:", description);
                mainWindow?.webContents.send("handleLog", "Preparing native patch startup activation.");
              },
            };
            const prepared = await prepareNativePatches(
              {
                runId: randomUUID(),
                targetPath: gameExecutablePath,
                packs,
                effective: [
                  ...vanillaPaths.map((packPath, priority) => ({
                    path: packPath,
                    priority: priority - vanillaPaths.length,
                  })),
                  ...packs.map((pack) => ({ ...pack, priority: vanillaPaths.length + pack.priority })),
                ],
                contributionsHandle: nativePatchContributionsHandle,
              },
              events,
            );
            nativePatchContributionsHandle = undefined;
            if (prepared.error?.kind === "pack") {
              reportGameLaunchError(prepared.error.message, undefined, prepared.userMessage ?? undefined);
              await cleanStagingAfterFailedLaunch();
              return;
            }
            if (prepared.error) {
              nativePatchPreparationUserMessage = prepared.userMessage ?? undefined;
              throw new NativePatchPackageError(
                prepared.error.message,
                prepared.error.packageIds,
                prepared.error.packages.map(patchIdentity),
              );
            }
            nativePatchPlanHandle = prepared.planHandle ?? undefined;
            let nativeLaunchResult;
            if (nativePatchPlanHandle) {
              for (const preparedPackage of prepared.packages) {
                const message = `Native patch ${preparedPackage.id}@${preparedPackage.version}: ${preparedPackage.sourcePackPath} (${preparedPackage.manifestPath})`;
                log(message);
                mainWindow?.webContents.send("handleLog", message);
              }
              const args = {
                planHandle: nativePatchPlanHandle,
                appDataPath,
                platform: process.platform,
                steamId: gameToSteamId.wh3,
                gameArguments: buildGameLaunchArguments(fileNameWithModList, saveName),
                gameWorkingDirectory: gamePath,
                ...nativePatchHelperResourceCandidates(),
              };
              nativeHelperMayBeRunning = true;
              nativeLaunchResult = await launchNativePatches(args, events);
              nativePatchPlanHandle = undefined;
            }
            if (!nativeLaunchResult || nativeLaunchResult.kind === "unpatched") {
              nativeHelperMayBeRunning = false;
              isPreparingNativePatches = false;
              const launchResult = await launchNormally();
              launched = launchResult.started;
              if (!launchResult.started) launchFailureMessage = launchResult.message;
            } else if (nativeLaunchResult.kind === "started") {
              launched = true;
            } else {
              const acknowledged = nativeLaunchResult.cancellationAcknowledged === true;
              nativeHelperMayBeRunning = !acknowledged;
              const message = nativeLaunchResult.message ?? "Native patch helper launch failed.";
              launchFailureMessage = acknowledged
                ? message
                : `${message} Startup state is unknown; launch files and staged mods were retained. Check the game process before trying again.`;
              launchFailureUserMessage = nativeLaunchResult.userMessage ?? undefined;
            }
          } else {
            const indexedPacks = new Map<string, NativePatchPack>();
            const indexNativePatchPack = async (packPath: string, priority: number): Promise<NativePatchPack> => {
              const key = pathIdentity(packPath);
              const existing = indexedPacks.get(key);
              if (existing) {
                existing.priority = Math.max(existing.priority, priority);
                return existing;
              }
              if (!fs.existsSync(packPath) || !fs.statSync(packPath).isFile()) {
                throw new Error(`Final WH3 pack is missing: ${packPath}`);
              }
              const packIndex = await readPack(packPath, {
                skipParsingTables: true,
                skipSorting: true,
              });
              const stats = fs.statSync(packPath);
              if (!packIndex.packHeader || packIndex.packHeader.pack_file_count !== packIndex.packedFiles.length) {
                throw new Error(`Could not read the complete pack index for ${packPath}`);
              }
              for (const entry of packIndex.packedFiles) {
                if (
                  !Number.isSafeInteger(entry.file_size) ||
                  entry.file_size < 0 ||
                  !Number.isSafeInteger(entry.start_pos) ||
                  entry.start_pos < 0 ||
                  entry.start_pos + entry.file_size > stats.size
                ) {
                  throw new Error(`Invalid packed-file index range for ${entry.name} in ${packPath}`);
                }
              }
              const displayName =
                modNamesByPath.get(key) ?? modNamesByFileName.get(nodePath.basename(packPath).toLowerCase());
              const indexed = { path: packPath, pack: packIndex, priority, displayName };
              indexedPacks.set(key, indexed);
              return indexed;
            };
            const enabledPacks: NativePatchPack[] = [];
            // Only packs that may carry native patch manifests or flow contributions need a full index;
            // the cached header scan tells us cheaply. Runtime flow contributions keep their source
            // pack's priority, so those source packs are indexed too.
            const runtimeContributionPackKeys = new Set(
              runtimeNativePatchContributions.map((contribution) => pathIdentity(contribution.sourcePackPath)),
            );
            for (const [priority, packPath] of enabledPackPaths.entries()) {
              if (!runtimeContributionPackKeys.has(pathIdentity(packPath))) {
                if (!fs.existsSync(packPath) || !fs.statSync(packPath).isFile()) {
                  throw new Error(`Final WH3 pack is missing: ${packPath}`);
                }
                let mayHaveNativePatches = true;
                try {
                  mayHaveNativePatches = (await readPackHeaderCached(packPath)).hasNativePatches !== false;
                } catch {
                  // fall back to a full index
                }
                if (!mayHaveNativePatches) continue;
              }
              const indexed = await indexNativePatchPack(packPath, priority);
              if (!enabledPacks.includes(indexed)) enabledPacks.push(indexed);
            }
            void savePackHeaderCache();
            const nativePlan = await buildNativePatchLaunchPlan({
              runId: randomUUID(),
              targetPath: gameExecutablePath,
              enabledPacks,
              runtimeContributions: runtimeNativePatchContributions,
              onSkippedPackage: reportNativePatchSkip,
              effectiveContentPacks: async () => {
                const vanillaPaths = getVanillaPackPathsInLoadOrder().filter(
                  (packPath) => nodePath.extname(packPath).toLowerCase() === ".pack",
                );
                const contentPacks: NativePatchPack[] = [];
                for (const [priority, packPath] of vanillaPaths.entries()) {
                  contentPacks.push(await indexNativePatchPack(packPath, priority - vanillaPaths.length));
                }
                for (const [priority, packPath] of enabledPackPaths.entries()) {
                  contentPacks.push(await indexNativePatchPack(packPath, vanillaPaths.length + priority));
                }
                return contentPacks;
              },
            });
            if (!nativePlan) {
              isPreparingNativePatches = false;
              const launchResult = await launchNormally();
              launched = launchResult.started;
              if (!launchResult.started) launchFailureMessage = launchResult.message;
            } else {
              for (const prepared of nativePlan.packages) {
                const message = `Native patch ${prepared.manifest.package.id}@${prepared.manifest.package.version}: ${prepared.sourcePackPath} (${prepared.manifestPath})`;
                log(message);
                mainWindow?.webContents.send("handleLog", message);
              }
              nativeHelperMayBeRunning = true;
              const nativeLaunchResult = await launchNativePatchPlan({
                plan: nativePlan,
                appDataPath,
                platform: process.platform,
                steamId: gameToSteamId.wh3,
                gameArguments: buildGameLaunchArguments(fileNameWithModList, saveName),
                gameWorkingDirectory: gamePath,
                onSkippedPackage: reportNativePatchSkip,
                onAttempt: (invocation) => {
                  const description = [invocation.command, ...invocation.args]
                    .map((arg) => JSON.stringify(arg))
                    .join(" ");
                  console.log("Native patch helper launch:", description);
                  mainWindow?.webContents.send("handleLog", "Preparing native patch startup activation.");
                },
              });
              if (nativeLaunchResult.kind === "unpatched") {
                nativeHelperMayBeRunning = false;
                isPreparingNativePatches = false;
                const launchResult = await launchNormally();
                launched = launchResult.started;
                if (!launchResult.started) launchFailureMessage = launchResult.message;
              } else if (nativeLaunchResult.kind === "started") {
                launched = true;
              } else {
                nativeHelperMayBeRunning = !nativeLaunchResult.cancellationAcknowledged;
                launchFailureMessage = nativeLaunchResult.cancellationAcknowledged
                  ? nativeLaunchResult.message
                  : `${nativeLaunchResult.message} Startup state is unknown; launch files and staged mods were retained. Check the game process before trying again.`;
                launchFailureUserMessage = nativePatchUserMessage(
                  nativeLaunchResult.packages,
                  nativeLaunchResult.cancellationAcknowledged ? "stopped" : "unknown",
                );
              }
            }
          }
        } else {
          const launchResult = await launchNormally();
          launched = launchResult.started;
          if (!launchResult.started) launchFailureMessage = launchResult.message;
        }
        if (!launched) {
          reportGameLaunchError(launchFailureMessage || "Game launch failed.", undefined, launchFailureUserMessage);
          await cleanStagingAfterFailedLaunch();
          return;
        }
        reportLaunchOutcome({ started: true });
        isPreparingNativePatches = false;
        if (cleanUpWorkshopModStagingAfterGameExit && workshopStagingResult) {
          appData.workshopStagingCleanupPending = true;
          appData.workshopStagingCleanupGamePath = gamePath;
        }
        appData.compatData = {
          packTableCollisions: [],
          packFileCollisions: [],
          missingTableReferences: {},
          uniqueIdsCollisions: {},
          scriptListenerCollisions: {},
          packFileAnalysisErrors: {},
          missingFileRefs: {},
        };
        appData.packsData = [];
        appData.queuedSkillsData = undefined;
        releasePackFileCachesAfterLaunch();
        if (startGameOptions.isClosedOnPlay) {
          await new Promise((resolve) => {
            setTimeout(resolve, 5000);
          });
          app.exit();
        }
      } catch (e) {
        const wasCanceled =
          !stagingCompleted &&
          (workshopStagingRun?.canceled || workshopStagingRun?.controller.signal.aborted || event.sender.isDestroyed());
        if (wasCanceled || (e instanceof WorkshopModStagingError && e.code === "CANCELED")) {
          if (e instanceof WorkshopModStagingError && e.code === "CANCELED" && workshopStagingRun) {
            workshopStagingRun.canceled = true;
          }
          stagingFailureMessage = "Workshop mod staging canceled.";
          return;
        }

        await cleanStagingAfterFailedLaunch();
        if (e instanceof WorkshopModStagingError) {
          const message =
            e.code === "INSUFFICIENT_SPACE"
              ? i18n.t("automaticWorkshopStagingInsufficientSpace", {
                  required: formatWorkshopStagingBytes(e.requiredBytes ?? 0),
                  available: formatWorkshopStagingBytes(e.availableBytes ?? 0),
                  destination: e.destinationPath || WORKSHOP_MOD_STAGING_FOLDER,
                })
              : e.code === "SYMLINK_UNAVAILABLE"
                ? i18n.t("automaticWorkshopStagingSymlinkUnavailable")
                : i18n.t("automaticWorkshopStagingFailed", { error: e.message });
          stagingFailureMessage = message;
          reportGameLaunchError(message, e);
        } else {
          stagingFailureMessage = e instanceof Error ? e.message : String(e);
          if (isPreparingNativePatches) {
            reportGameLaunchError(
              stagingFailureMessage,
              e,
              e instanceof Error && e.message.startsWith("Native Patch flow failed:")
                ? e.message
                : (nativePatchPreparationUserMessage ??
                    nativePatchUserMessage(e instanceof NativePatchPackageError ? e.packages : [], "stopped")),
            );
          } else console.log(e);
        }
      } finally {
        for (const handle of [nativePatchContributionsHandle, nativePatchPlanHandle]) {
          if (!handle) continue;
          try {
            await discardNativePatchHandle(handle);
          } catch (error) {
            console.warn("Could not discard native patch handle:", error);
          }
        }
        // No-op after a successful launch; otherwise covers every early return and failure.
        reportLaunchOutcome({
          started: false,
          message: lastLaunchErrorMessage || stagingFailureMessage || "The launch stopped before the game started.",
        });
        if (workshopStagingRun && !stagingCompleted) {
          const canceled =
            workshopStagingRun.canceled || workshopStagingRun.controller.signal.aborted || event.sender.isDestroyed();
          if (canceled) {
            reportStagingProgress(
              {
                ...workshopStagingRun.lastProgress,
                phase: "canceled",
                message: "Workshop mod staging canceled.",
              },
              "cancelled",
              { stage: "canceled", detail: "Workshop mod staging canceled." },
            );
          } else {
            reportStagingProgress(
              {
                ...workshopStagingRun.lastProgress,
                message: stagingFailureMessage || "Workshop mod staging failed.",
              },
              "failed",
              {
                stage: "failed",
                detail: stagingFailureMessage || "Workshop mod staging failed.",
                error: stagingFailureMessage,
              },
            );
          }
          if (activeWorkshopStagingRun === workshopStagingRun) activeWorkshopStagingRun = undefined;
        }
      }
    },
  );
  ipcMain.on("skipWorkshopModOptimization", (event, requestedRunId?: string) => {
    const run = activeWorkshopStagingRun;
    if (!run || run.senderId !== event.sender.id || run.canceled) return;
    if (typeof requestedRunId === "string" && requestedRunId.length > 0 && requestedRunId !== run.runId) return;
    run.skipOptimizationController.abort();
  });
  const getCurrentGamePath = () => appData.gamesToGameFolderPaths[appData.currentGame]?.gamePath;
  ipcMain.handle("getWorkshopOptimizerCacheInfo", async () => {
    try {
      const gamePath = getCurrentGamePath();
      if (!gamePath) return { success: true, size: 0, hasContents: false, lastRun: lastOptimizerRunText };
      return {
        success: true,
        ...(await getWorkshopOptimizerCache(gamePath).getInfo()),
        lastRun: lastOptimizerRunText,
      };
    } catch (error) {
      return {
        success: false,
        size: 0,
        hasContents: false,
        error: error instanceof Error ? error.message : String(error),
      };
    }
  });
  ipcMain.handle("getWorkshopOptimizerRunReport", async () => {
    lastOptimizerRunReport ??= await loadOptimizerRunReport(app.getPath("userData"));
    return lastOptimizerRunReport;
  });
  ipcMain.handle("clearWorkshopOptimizerCache", async (_event, options?: { stopBackground?: boolean }) => {
    // Leaving copy mode: the background has nothing to do any more, wait until its job has really ended.
    if (options?.stopBackground) await getOptimizerBackground()?.stop();
    // A launch or a background job is reading from and writing to this folder, and a running game may
    // have staged packs open that are hard links of its entries.
    if (isOptimizerCacheBusy()) {
      return { success: false, code: "STAGING_ACTIVE", error: i18n.t("workshopOptimizerCacheBusy") };
    }
    try {
      const gamePath = getCurrentGamePath();
      if (gamePath) await getWorkshopOptimizerCache(gamePath).clear();
      getOptimizerBackground()?.markStale();
      lastOptimizerRunText = undefined;
      return { success: true };
    } catch (error) {
      const message = i18n.t("workshopOptimizerCacheClearFailed", {
        error: error instanceof Error ? error.message : String(error),
      });
      return { success: false, code: "CLEAR_FAILED", error: message };
    }
  });
  ipcMain.handle("openWorkshopOptimizerReport", async (_event, modName: string) => {
    const gamePath = getCurrentGamePath();
    const reportPath = gamePath ? getWorkshopOptimizerCache(gamePath).reportPathFor(String(modName)) : "";
    const failure =
      reportPath && fs.existsSync(reportPath)
        ? await shell.openPath(reportPath)
        : i18n.t("workshopOptimizerReportMissing");
    if (failure) {
      mainWindow?.webContents.send("addToast", { type: "info", messages: [failure], startTime: Date.now() } as Toast);
      return { success: false, error: failure };
    }
    return { success: true };
  });
  ipcMain.on(
    "updateWorkshopOptimizerBackground",
    (
      _event,
      enabledMods: Mod[],
      settings: {
        optimize: boolean;
        workshopModStagingMode: string;
        optimizerOptions?: WorkshopOptimizerOptions;
        compressRigidModels?: boolean;
      },
    ) => {
      const gamePath = getCurrentGamePath();
      const dataFolder = appData.gamesToGameFolderPaths[appData.currentGame]?.dataFolder;
      if (!gamePath || !dataFolder) return;
      const payload: BackgroundModsPayload = {
        gamePath,
        dataFolder,
        optimizerOptions: normalizeWorkshopOptimizerOptions(settings.optimizerOptions),
        compressRigidModels:
          typeof settings.compressRigidModels === "boolean" ? settings.compressRigidModels : undefined,
        mods: sortByNameAndLoadOrder(enabledMods.filter((mod) => mod.isEnabled)).map((mod) => ({
          name: mod.name,
          path: mod.path,
          modDirectory: mod.modDirectory,
          sourceKind: getModSourceKind(mod),
          isInModding: mod.isInModding,
          workshopId: mod.workshopId,
          reqModIdToName: mod.reqModIdToName,
          dependencyPacks: mod.dependencyPacks,
        })),
      };
      updateOptimizerBackground(payload, { ...settings, currentGame: appData.currentGame });
    },
  );
  ipcMain.on("cancelWorkshopOptimizerBackground", () => getOptimizerBackground()?.cancel());
  ipcMain.on("runWorkshopOptimizerBackgroundNow", async (event) => {
    // Runs like the optimization of a game launch: the launch progress card shows it and can cancel it.
    if (activeWorkshopStagingRun) return;
    const background = getOptimizerBackground();
    if (!background) return;
    const run: ActiveWorkshopStagingRun = {
      runId: randomUUID(),
      senderId: event.sender.id,
      controller: new AbortController(),
      skipOptimizationController: new AbortController(),
      canceled: false,
      lastProgress: { phase: "planning", current: 0, total: 0 },
    };
    activeWorkshopStagingRun = run;
    run.controller.signal.addEventListener("abort", () => background.cancel(), { once: true });
    const send = (
      status: "running" | "complete" | "cancelled" | "failed",
      overrides: Partial<WorkshopModStagingProgressEvent> = {},
    ) =>
      sendWorkshopStagingProgress(event.sender, {
        runId: run.runId,
        status,
        stage: "optimizing",
        ...overrides,
      } as WorkshopModStagingProgressEvent);
    send("running", { stage: "preparing", completedMods: 0, totalMods: 0, detail: "Preparing…" });
    foregroundOptimizerStatus = (status) => {
      if (run.canceled || status.state !== "running") return;
      send("running", {
        percent: status.total > 0 ? Math.round(((status.done + (status.fraction ?? 0)) / status.total) * 100) : 0,
        completedMods: status.done,
        totalMods: status.total,
        currentMod: status.currentMod,
      });
    };
    setOptimizerForegroundRun(true);
    let outcome: Awaited<ReturnType<typeof background.runNow>> | undefined;
    try {
      outcome = await background.runNow();
    } finally {
      setOptimizerForegroundRun(false);
      foregroundOptimizerStatus = undefined;
      if (activeWorkshopStagingRun === run) activeWorkshopStagingRun = undefined;
      send(run.canceled ? "cancelled" : "complete", { stage: run.canceled ? "cleaning" : "complete", percent: 100 });
    }
    if (outcome !== "nothingToDo") return;
    mainWindow?.webContents.send("addToast", {
      type: "info",
      messages: [i18n.t("optimizeNowUpToDate")],
      startTime: Date.now(),
    } as Toast);
  });
  // "Check visual assets" (per mod): runs the host's check action; see workshopModOptimizer/visualCheckIpc.ts.
  registerVisualAssetCheckIpc(mainWindow);
  registerGameLogIpc(mainWindow);
  // Rust backend commands: lazy, so startup does not load the addon for this.
  registerBackendIpc();
  ipcMain.handle("getWorkshopOptimizerBackgroundStatus", () => getOptimizerBackground()?.getStatus());
  ipcMain.on("cancelWorkshopModStaging", (event, requestedRunId?: string) => {
    const run = activeWorkshopStagingRun;
    if (!run || run.senderId !== event.sender.id) return;
    if (typeof requestedRunId === "string" && requestedRunId.length > 0 && requestedRunId !== run.runId) return;
    if (run.canceled) return;

    run.canceled = true;
    run.controller.abort();
    sendWorkshopStagingProgress(event.sender, {
      ...makeWorkshopStagingProgressEvent(run.runId, run.lastProgress, "canceling", {
        stage: "cleaning",
        detail: "Canceling Workshop mod staging…",
      }),
      status: "canceling",
    });
  });
  /**
   * Writes a compatibility report to a file the user picks.
   *
   * The renderer supplies either canonical JSON for comparing builds or a self-contained HTML view;
   * this handler selects the matching save-dialog filter and writes the text unchanged.
   */
  ipcMain.handle("exportCompatReport", async (event, reportText: string, suggestedName: string) => {
    const requestingWindow = BrowserWindow.fromWebContents(event.sender);
    try {
      const extension = nodePath.extname(suggestedName).slice(1).toLowerCase();
      const filters =
        extension === "html" ? [{ name: "HTML", extensions: ["html"] }] : [{ name: "JSON", extensions: ["json"] }];
      const result = await dialog.showSaveDialog(requestingWindow || mainWindow || new BrowserWindow(), {
        defaultPath: nodePath.join(app.getPath("documents"), suggestedName),
        filters,
      });
      if (result.canceled || !result.filePath) return { success: false, canceled: true };

      await fs.promises.writeFile(result.filePath, reportText, "utf8");
      return { success: true, savedPath: result.filePath };
    } catch (error) {
      console.error("Error exporting compat report:", error);
      return { success: false, error: error instanceof Error ? error.message : "Unknown error" };
    } finally {
      if (requestingWindow && !requestingWindow.isDestroyed()) requestingWindow.focus();
    }
  });
  /**
   * Writes the campaign map data to a JSON file the user picks.
   *
   * Defaults to the game folder because that is where the game reads a hand-written map.json from.
   */
  ipcMain.handle(
    "exportRegionOwnership",
    async (
      event,
      json: string,
      suggestedName: string,
    ): Promise<{ success: boolean; savedPath?: string; canceled?: boolean; error?: string }> => {
      const requestingWindow = BrowserWindow.fromWebContents(event.sender);
      let savedPath: string | undefined;
      try {
        const defaultDirectory =
          appData.gamesToGameFolderPaths[appData.currentGame]?.gamePath || app.getPath("documents");
        const result = await dialog.showSaveDialog(requestingWindow || mainWindow || new BrowserWindow(), {
          defaultPath: nodePath.join(defaultDirectory, suggestedName || "map.json"),
          filters: [{ name: "JSON", extensions: ["json"] }],
        });
        if (result.canceled || !result.filePath) return { success: false, canceled: true };

        savedPath = result.filePath.toLowerCase().endsWith(".json") ? result.filePath : `${result.filePath}.json`;
        await fs.promises.writeFile(savedPath, json, "utf8");
        return { success: true, savedPath };
      } catch (error) {
        console.error("Error exporting region ownership:", error);
        return {
          success: false,
          savedPath,
          error: error instanceof Error ? error.message : "Unknown error",
        };
      } finally {
        if (requestingWindow && !requestingWindow.isDestroyed()) requestingWindow.focus();
      }
    },
  );
  /** Reads a region ownership file the user picks. Parsing stays in the renderer, with the map it applies to. */
  ipcMain.handle(
    "importRegionOwnership",
    async (
      event,
      saveName?: string,
    ): Promise<{
      success: boolean;
      text?: string;
      filePath?: string;
      campaignKey?: string | null;
      warnings?: string[];
      canceled?: boolean;
      error?: string;
    }> => {
      const requestingWindow = BrowserWindow.fromWebContents(event.sender);
      try {
        if (saveName !== undefined) {
          // A save picked from the list: no dialog, and the name must stay inside the saves folder.
          const savesFolder = nodePath.resolve(await getSavesFolderPath());
          const savePath = nodePath.resolve(savesFolder, saveName);
          if (
            !saveName ||
            nodePath.basename(saveName) !== saveName ||
            nodePath.dirname(savePath) !== savesFolder ||
            !/\.save$/i.test(saveName)
          ) {
            return { success: false, error: "Invalid save name" };
          }
          return await readSaveForMap(savePath);
        }
        const defaultDirectory =
          appData.gamesToGameFolderPaths[appData.currentGame]?.gamePath || app.getPath("documents");
        const result = await showOpenDialog(requestingWindow || mainWindow || new BrowserWindow(), {
          properties: ["openFile"],
          defaultPath: defaultDirectory,
          filters: [{ name: "Map files", extensions: ["json", "save", "esf"] }],
        });
        if (result.canceled || result.filePaths.length === 0) return { success: false, canceled: true };

        const filePath = result.filePaths[0];
        if (/\.(save|esf)$/i.test(filePath)) return await readSaveForMap(filePath);
        return { success: true, text: await fs.promises.readFile(filePath, "utf8"), filePath };
      } catch (error) {
        console.error("Error importing region ownership:", error);
        return { success: false, error: error instanceof Error ? error.message : "Unknown error" };
      } finally {
        if (requestingWindow && !requestingWindow.isDestroyed()) requestingWindow.focus();
      }
    },
  );
  /** Writes the map panel's edits into a copy of the save it was imported from. */
  ipcMain.handle(
    "exportCampaignSave",
    async (
      event,
      sourcePath: string,
      edits: import("./esfMap/campaignSaveTypes").CampaignSaveEdits,
    ): Promise<{
      success: boolean;
      savedPath?: string;
      applied?: string[];
      skipped?: string[];
      canceled?: boolean;
      error?: string;
    }> => {
      const requestingWindow = BrowserWindow.fromWebContents(event.sender);
      try {
        if (typeof sourcePath !== "string" || !/\.save$/i.test(sourcePath) || !fs.existsSync(sourcePath)) {
          return { success: false, error: "The source save is no longer available" };
        }
        const sourceName = nodePath.basename(sourcePath).replace(/\.save$/i, "");
        const result = await dialog.showSaveDialog(requestingWindow || mainWindow || new BrowserWindow(), {
          defaultPath: nodePath.join(await getSavesFolderPath(), `${sourceName}_edited.save`),
          filters: [{ name: "Warhammer save", extensions: ["save"] }],
        });
        if (result.canceled || !result.filePath) return { success: false, canceled: true };
        const savedPath = /\.save$/i.test(result.filePath) ? result.filePath : `${result.filePath}.save`;
        if (nodePath.resolve(savedPath).toLowerCase() === nodePath.resolve(sourcePath).toLowerCase()) {
          return { success: false, error: "Choose a different file; the source save is never overwritten" };
        }
        const written = await writeCampaignSave(sourcePath, savedPath, edits);
        return { success: true, savedPath, applied: written.applied, skipped: written.skipped };
      } catch (error) {
        console.error("Error exporting campaign save:", error);
        return { success: false, error: error instanceof Error ? error.message : "Unknown error" };
      } finally {
        if (requestingWindow && !requestingWindow.isDestroyed()) requestingWindow.focus();
      }
    },
  );
  ipcMain.handle("selectDirectory", async (event, defaultPath?: string) => {
    // Parent the dialog on whichever window asked, not always the main one: parenting it elsewhere
    // moves focus to that window, and the caller is left behind when the dialog closes.
    const requestingWindow = BrowserWindow.fromWebContents(event.sender);
    try {
      const result = await showOpenDialog(requestingWindow || mainWindow || new BrowserWindow(), {
        properties: ["openDirectory"],
        ...(defaultPath ? { defaultPath } : {}),
      });
      if (!result.canceled && result.filePaths.length > 0) {
        return result.filePaths[0];
      }
      return undefined;
    } catch (error) {
      console.error("Error selecting directory:", error);
      return undefined;
    } finally {
      // A modal dialog on Windows can hand focus back to the main window rather than its own parent.
      if (requestingWindow && !requestingWindow.isDestroyed()) requestingWindow.focus();
    }
  });
  ipcMain.handle("selectImportFiles", async (event): Promise<string[]> => {
    const requestingWindow = BrowserWindow.fromWebContents(event.sender);
    try {
      const result = await showOpenDialog(requestingWindow || mainWindow || new BrowserWindow(), {
        properties: ["openFile", "multiSelections"],
      });
      return result.canceled ? [] : result.filePaths;
    } catch (error) {
      console.error("Error selecting import files:", error);
      return [];
    } finally {
      if (requestingWindow && !requestingWindow.isDestroyed()) requestingWindow.focus();
    }
  });
  ipcMain.handle("selectImportFolders", async (event): Promise<string[]> => {
    const requestingWindow = BrowserWindow.fromWebContents(event.sender);
    try {
      const result = await showOpenDialog(requestingWindow || mainWindow || new BrowserWindow(), {
        properties: ["openDirectory", "multiSelections"],
      });
      return result.canceled ? [] : result.filePaths;
    } catch (error) {
      console.error("Error selecting import folders:", error);
      return [];
    } finally {
      if (requestingWindow && !requestingWindow.isDestroyed()) requestingWindow.focus();
    }
  });
  ipcMain.handle(
    "planPackImportFromDisk",
    async (event, packPath: string, sources: PackImportSource[], targetFolder: string): Promise<PackImportPlan> => {
      try {
        const unsavedPath = appData.unsavedPacksData[packPath] ?? [];
        const deletedKeys = new Set((appData.deletedPackFilePaths[packPath] ?? []).map(normalizePackFilePathKey));
        const packFilePaths = packPath.startsWith("memory://")
          ? (findPackByPath(packPath)?.packedFiles ?? []).map((file) => file.name)
          : await createMainCommands().packFilesList({ path: packPath, game: appData.currentGame });

        return await planPackImport({
          sources,
          targetFolder,
          existingPackFilePaths: {
            pack: packFilePaths.filter((name) => !deletedKeys.has(normalizePackFilePathKey(name))),
            unsaved: unsavedPath.map((packedFile) => packedFile.name),
          },
          readDir: async (directoryPath) =>
            (await fs.promises.readdir(directoryPath, { withFileTypes: true })).map((entry) => ({
              name: entry.name,
              kind: entry.isDirectory() ? "folder" : "file",
            })),
        });
      } catch (error) {
        console.error("Error planning pack import:", error);
        return {
          items: [],
          errors: [
            {
              diskPath: "",
              message: error instanceof Error ? error.message : "Failed to plan pack import",
            },
          ],
        };
      }
    },
  );
  ipcMain.handle(
    "applyPackImportFromDisk",
    async (event, packPath: string, items: PackImportItem[]): Promise<PackImportApplyResult> => {
      const errors: Array<{ diskPath: string; message: string }> = [];
      let importedCount = 0;
      let tableSchemasPromise: Promise<Record<string, DBVersion[]>> | undefined;

      try {
        if (!Array.isArray(items)) {
          return {
            success: false,
            importedCount: 0,
            errors: [{ diskPath: "", message: "Invalid pack import item list" }],
          };
        }

        for (const item of items) {
          try {
            const buffer = await fs.promises.readFile(item.diskPath);
            // Only a TSV needs the schema, and loading it decompresses the whole schema file - a
            // folder of loose assets must not pay for that.
            const tableSchemas = item.isRpfmTsv
              ? await (tableSchemasPromise ??= getSchemaForGame(appData.currentGame))
              : {};
            const importedFile = buildImportedPackedFile(item, buffer, tableSchemas, decodePackedFileText);
            if (!importedFile.buffer) throw new Error("Imported file has no payload");
            await stagePackOperations(
              packPath,
              [{ kind: "upsertBytes", name: importedFile.name, bytesBase64: importedFile.buffer.toString("base64") }],
              [importedFile],
            );
            importedCount += 1;
          } catch (error) {
            errors.push({
              diskPath: item.diskPath,
              message: error instanceof Error ? error.message : "Failed to import file",
            });
          }
        }

        return { success: errors.length === 0, importedCount, errors };
      } catch (error) {
        console.error("Error applying pack import:", error);
        return {
          success: false,
          importedCount,
          errors: [
            ...errors,
            { diskPath: "", message: error instanceof Error ? error.message : "Failed to import files" },
          ],
        };
      }
    },
  );
  ipcMain.handle(
    "exportPackedFilesToDirectory",
    async (
      event,
      packPath: string,
      outputDirectory: string,
      filePaths: string[] | "all",
    ): Promise<PackExportResult> => {
      const skipped: Array<{ name: string; reason: string }> = [];
      let writtenCount = 0;
      const writeErrors: string[] = [];
      let nativePackReader: Awaited<ReturnType<typeof openNativePackReaderAsync>> = undefined;

      const addSkipped = (name: string, reason: string) => skipped.push({ name, reason });
      const writeOutput = async (name: string, relativePath: string, contents: string | Buffer) => {
        const outputPath = resolveExportOutputPath(outputDirectory, relativePath);
        if (!outputPath) {
          addSkipped(name, "Invalid output path");
          return false;
        }
        try {
          await fsExtra.ensureDir(nodePath.dirname(outputPath));
          await fs.promises.writeFile(outputPath, contents);
          writtenCount += 1;
          return true;
        } catch (error) {
          writeErrors.push(`${name}: ${error instanceof Error ? error.message : "Failed to write file"}`);
          return false;
        }
      };

      try {
        if (!outputDirectory) return { success: false, writtenCount, skipped, error: "No output directory selected" };
        if (filePaths !== "all" && !Array.isArray(filePaths)) {
          return { success: false, writtenCount, skipped, error: "Invalid export file list" };
        }

        const game = appData.currentGame;
        const schemaPath = getSchemaFilePath(game);

        const unsavedFiles = appData.unsavedPacksData[packPath] ?? [];
        const deletedKeys = new Set((appData.deletedPackFilePaths[packPath] ?? []).map(normalizePackFilePathKey));
        const packPathKey = packPath.replaceAll("/", "\\").toLowerCase();
        const indexedPack = appData.packsData.find(
          (pack) => pack.path === packPath || pack.path.replaceAll("/", "\\").toLowerCase() === packPathKey,
        );
        let indexedFiles = indexedPack?.packedFiles;
        let coreEntries: CorePackEntry[] = [];
        const coreEntryIndexByName = new Map<string, number>();
        if (!packPath.startsWith("memory://")) {
          try {
            nativePackReader = await openNativePackReaderAsync(packPath, { game });
            if (!nativePackReader) throw new Error("WHMM native addon is unavailable for pack export");
            coreEntries = nativePackReader.toCorePack().entries;
            for (const [entryIndex, entry] of coreEntries.entries()) {
              const key = normalizePackFilePathKey(entry.name);
              if (!coreEntryIndexByName.has(key)) coreEntryIndexByName.set(key, entryIndex);
            }
            indexedFiles ??= coreEntries.map(
              (entry) =>
                ({
                  name: entry.name,
                  file_size: entry.file_size,
                  start_pos: entry.start_pos,
                  is_compressed: entry.is_compressed,
                  file_name_hash: entry.file_name_hash,
                }) as PackedFile,
            );
          } catch (error) {
            writeErrors.push(error instanceof Error ? error.message : "Could not read pack index");
          }
        }

        const requestedKeys =
          filePaths === "all" ? undefined : new Set(filePaths.map((filePath) => normalizePackFilePathKey(filePath)));
        const candidates = new Map<string, { name: string; source: "unsaved" | "pack"; packedFile?: PackedFile }>();
        for (const packedFile of unsavedFiles) {
          const key = normalizePackFilePathKey(packedFile.name);
          if (requestedKeys && !requestedKeys.has(key)) continue;
          candidates.set(key, { name: packedFile.name, source: "unsaved", packedFile });
        }
        for (const packedFile of indexedFiles ?? []) {
          const key = normalizePackFilePathKey(packedFile.name);
          if (deletedKeys.has(key)) continue;
          if (requestedKeys && !requestedKeys.has(key)) continue;
          if (!candidates.has(key)) candidates.set(key, { name: packedFile.name, source: "pack", packedFile });
        }
        if (requestedKeys) {
          for (const requestedPath of filePaths) {
            const key = normalizePackFilePathKey(requestedPath);
            if (deletedKeys.has(key)) continue;
            if (!candidates.has(key))
              candidates.set(key, { name: normalizePackFilePath(requestedPath), source: "pack" });
          }
        }

        const dbCandidates = [...candidates.values()].filter((candidate) => parseDBTablePath(candidate.name));
        const rawCandidates = [...candidates.values()].filter((candidate) => !parseDBTablePath(candidate.name));
        const unsavedKeys = new Set<string>();
        const rawPackKeys = new Set<string>();

        for (const candidate of dbCandidates.filter((entry) => entry.source === "unsaved")) {
          unsavedKeys.add(normalizePackFilePathKey(candidate.name));
          const packedFile = candidate.packedFile;
          const parsedPath = parseDBTablePath(candidate.name);
          const schema = isLocPackedFilePath(candidate.name)
            ? LocVersion
            : (packedFile?.tableSchema ?? (packedFile && getDBVersion(packedFile)));
          if (!packedFile?.schemaFields || !schema || !parsedPath) {
            addSkipped(candidate.name, "No matching parsed table schema");
            continue;
          }
          const rows = chunkSchemaIntoRows(packedFile.schemaFields, schema);
          const content = buildRpfmTsvContent({
            packedFilePath: candidate.name,
            tableName: isLocPackedFilePath(candidate.name) ? "Loc" : parsedPath.dbName,
            version: isLocPackedFilePath(candidate.name) ? LocVersion.version : (packedFile.version ?? schema.version),
            schema,
            rows,
          });
          await writeOutput(candidate.name, getRpfmTsvExportPath(candidate.name), content);
        }

        for (const candidate of rawCandidates.filter((entry) => entry.source === "unsaved")) {
          unsavedKeys.add(normalizePackFilePathKey(candidate.name));
          const packedFile = candidate.packedFile;
          const buffer =
            packedFile?.buffer ?? (packedFile?.text != null ? Buffer.from(packedFile.text, "utf8") : undefined);
          if (!buffer) {
            addSkipped(candidate.name, "No readable unsaved payload");
            continue;
          }
          await writeOutput(candidate.name, candidate.name.replaceAll("\\", "/"), buffer);
        }

        const rawNames = rawCandidates.filter(
          (candidate) => candidate.source === "pack" && !unsavedKeys.has(normalizePackFilePathKey(candidate.name)),
        );
        for (const candidate of rawNames) rawPackKeys.add(normalizePackFilePathKey(candidate.name));
        if (packPath.startsWith("memory://")) {
          for (const candidate of rawNames) {
            const key = normalizePackFilePathKey(candidate.name);
            const packedFile = candidate.packedFile;
            const contents =
              packedFile?.buffer ?? (packedFile?.text != null ? Buffer.from(packedFile.text, "utf8") : undefined);
            if (contents) {
              await writeOutput(candidate.name, candidate.name.replaceAll("\\", "/"), contents);
              rawPackKeys.delete(key);
            }
          }
        } else if (rawPackKeys.size > 0 && nativePackReader) {
          for (const candidate of rawNames) {
            const key = normalizePackFilePathKey(candidate.name);
            const entryIndex = coreEntryIndexByName.get(key);
            if (entryIndex === undefined) continue;
            const entry = coreEntries[entryIndex];
            try {
              const buffer = await nativePackReader.readPayload(entryIndex);
              await writeOutput(entry.name, entry.name.replaceAll("\\", "/"), buffer);
              rawPackKeys.delete(key);
            } catch (error) {
              rawPackKeys.delete(key);
              const message = error instanceof Error ? error.message : "";
              addSkipped(
                entry.name,
                message.includes("exceeds configured") ? "File is too large" : "Could not read payload",
              );
            }
          }
        }
        for (const key of rawPackKeys) {
          const candidate = candidates.get(key);
          if (candidate) addSkipped(candidate.name, "File was not found in the pack");
        }

        const packDBCandidates = dbCandidates.filter((entry) => entry.source === "pack");
        for (let start = 0; start < packDBCandidates.length; start += 50) {
          const chunk = packDBCandidates.slice(start, start + 50);
          let packedFilesByKey = new Map<string, PackedFile>();
          if (!packPath.startsWith("memory://")) {
            try {
              const view = await createMainCommands().packView({
                path: packPath,
                game,
                schemaPath,
                selector: { kind: "files", fileNames: chunk.map((candidate) => candidate.name) },
                tsvExport: true,
              });
              packedFilesByKey = new Map(
                Object.values(view?.packedFiles ?? {}).map((packedFile) => [
                  normalizePackFilePathKey(packedFile.name),
                  packedFile as unknown as PackedFile,
                ]),
              );
            } catch (error) {
              for (const candidate of chunk)
                addSkipped(candidate.name, error instanceof Error ? error.message : "Could not read DB table");
              continue;
            }
          }

          for (const candidate of chunk) {
            const packedFile = packPath.startsWith("memory://")
              ? candidate.packedFile
              : packedFilesByKey.get(normalizePackFilePathKey(candidate.name));
            const parsedPath = parseDBTablePath(candidate.name);
            const schema = isLocPackedFilePath(candidate.name)
              ? LocVersion
              : (packedFile?.tableSchema ?? (packedFile && appData.currentGame === game && getDBVersion(packedFile)));
            if (
              !packedFile?.schemaFields ||
              !schema ||
              !parsedPath ||
              (packedFile.parseError && packedFile.schemaFields.length === 0)
            ) {
              addSkipped(candidate.name, "No matching parsed table schema");
              continue;
            }
            const rows = chunkSchemaIntoRows(packedFile.schemaFields, schema);
            const content = buildRpfmTsvContent({
              packedFilePath: candidate.name,
              tableName: isLocPackedFilePath(candidate.name) ? "Loc" : parsedPath.dbName,
              version: isLocPackedFilePath(candidate.name)
                ? LocVersion.version
                : (packedFile.version ?? schema.version),
              schema,
              rows,
            });
            await writeOutput(candidate.name, getRpfmTsvExportPath(candidate.name), content);
          }
        }

        const error = writeErrors.length > 0 ? writeErrors.join("\n") : undefined;
        return { success: !error, writtenCount, skipped, ...(error ? { error } : {}) };
      } catch (error) {
        console.error("Error exporting packed files:", error);
        return {
          success: false,
          writtenCount,
          skipped,
          error: error instanceof Error ? error.message : "Failed to export packed files",
        };
      } finally {
        nativePackReader?.close();
      }
    },
  );
  ipcMain.handle(
    "extractVisualsFilesToDirectory",
    async (
      _event,
      sessionId: string,
      outputDirectory: string,
      filePaths: string[],
      preserveFolders = true,
      preferredPackPath?: string,
      excludeCommonTextures = false,
      recursive = false,
    ): Promise<PackExportResult> => {
      const skipped: Array<{ name: string; reason: string }> = [];
      let writtenCount = 0;
      const errors: string[] = [];

      try {
        const session = visualsSessions.get(sessionId);
        if (!session) return { success: false, writtenCount, skipped, error: "Visuals session expired or missing" };
        if (!outputDirectory) return { success: false, writtenCount, skipped, error: "No output directory selected" };
        if (!Array.isArray(filePaths) || filePaths.length === 0) {
          return { success: false, writtenCount, skipped, error: "No files to extract" };
        }

        let filePathsToExtract = filePaths;
        const recursivelyResolvedFiles = new Map<string, { pack: Pack; packPath: string; fileName: string }>();
        if (recursive) {
          if (filePaths.length !== 1) {
            return {
              success: false,
              writtenCount,
              skipped,
              error: "Recursive Visuals extraction requires exactly one root file",
            };
          }

          const dependencyFileIds = new Map<string, number>();
          const dependencyTextCache = new Map<string, string | undefined>();
          const dependencyPackCache = new Map<string, Pack | undefined>();
          const dependencyResolveStartedAt = performance.now();
          const getDependencyFileId = (packPath: string) => {
            const packKey = packPath.replaceAll("\\", "/").toLowerCase();
            const existing = dependencyFileIds.get(packKey);
            if (existing !== undefined) return existing;
            const fileId = fs.openSync(packPath, "r");
            dependencyFileIds.set(packKey, fileId);
            return fileId;
          };

          let dependencyClosure: VisualDependencyClosure;
          try {
            dependencyClosure = await collectVisualDependencyClosure(filePaths[0], async (requestedPath) => {
              const requestedExtension = getSupportedVisualDependencyExtension(requestedPath);
              const resolved = await resolveVisualsFileInSession(session, requestedPath, {
                variantMeshDefinitionFallback: requestedExtension === "variantmeshdefinition",
                preferredPackPath,
                packCache: dependencyPackCache,
              });
              if (!resolved?.pack || !resolved.packPath || !resolved.fileName) return undefined;

              recursivelyResolvedFiles.set(normalizePackFilePathKey(resolved.fileName), {
                pack: resolved.pack,
                packPath: resolved.packPath,
                fileName: resolved.fileName,
              });

              const resolvedExtension = getSupportedVisualDependencyExtension(resolved.fileName);
              let text: string | undefined;
              if (
                resolvedExtension === "variantmeshdefinition" ||
                resolvedExtension === "wsmodel" ||
                resolvedExtension === "xml.material"
              ) {
                const cacheKey = `${resolved.packPath.replaceAll("\\", "/").toLowerCase()}|${normalizePackFilePathKey(
                  resolved.fileName,
                )}`;
                if (dependencyTextCache.has(cacheKey)) {
                  text = dependencyTextCache.get(cacheKey);
                } else {
                  const packedFile = findPackedFileCaseInsensitive(resolved.pack, resolved.fileName);
                  if (packedFile) {
                    let buffer = Buffer.allocUnsafe(packedFile.file_size);
                    fs.readSync(getDependencyFileId(resolved.packPath), buffer, 0, buffer.length, packedFile.start_pos);
                    if (packedFile.is_compressed) {
                      buffer = Buffer.from(await decompressPackedPayload(buffer, packedFile.name));
                    }
                    text = decodePackedAssetText(buffer);
                  }
                  dependencyTextCache.set(cacheKey, text);
                }
              }

              return { resolvedPath: resolved.fileName, text };
            });
          } finally {
            for (const fileId of dependencyFileIds.values()) {
              try {
                fs.closeSync(fileId);
              } catch (error) {
                console.warn("Failed to close Visuals dependency pack handle:", error);
              }
            }
          }

          console.log(
            `[Visuals isolated] resolved ${dependencyClosure.paths.length} supported file(s) from ${filePaths[0]} in ${(
              performance.now() - dependencyResolveStartedAt
            ).toFixed(0)}ms`,
          );
          filePathsToExtract = dependencyClosure.paths;
          skipped.push(
            ...dependencyClosure.missing.map((name) => ({
              name,
              reason: "Referenced file was not found in the visuals packs",
            })),
          );
          if (filePathsToExtract.length === 0) {
            return {
              success: false,
              writtenCount,
              skipped,
              error: "No supported Visuals files were resolved from the root file",
            };
          }
        }

        const uniqueRequestedPaths = Array.from(
          new Map(
            filePathsToExtract
              .map((filePath) => [normalizePackFilePathKey(filePath), filePath] as const)
              .filter(([key]) => key.length > 0),
          ).values(),
        );
        const filesByPack = new Map<
          string,
          {
            pack: Pack;
            packPath: string;
            files: Array<{ requestedPath: string; fileName: string; outputPath: string }>;
          }
        >();
        const outputDirectories = new Set<string>();
        const flatOutputNames = new Set<string>();

        for (const requestedPath of uniqueRequestedPaths) {
          const recursiveResolved = recursive
            ? recursivelyResolvedFiles.get(normalizePackFilePathKey(requestedPath))
            : undefined;
          const resolved =
            recursiveResolved ?? (await resolveVisualsFileInSession(session, requestedPath, { preferredPackPath }));
          if (!resolved?.pack || !resolved.packPath || !resolved.fileName) {
            skipped.push({ name: requestedPath, reason: "File was not found in the visuals packs" });
            continue;
          }

          if (excludeCommonTextures && /(?:^|[\\/])commontextures(?:[\\/]|$)/i.test(resolved.fileName)) {
            skipped.push({ name: requestedPath, reason: "Commontextures file excluded" });
            continue;
          }

          if (!preserveFolders) {
            const flatName = nodePath.posix.basename(resolved.fileName.replaceAll("\\", "/"));
            const flatKey = flatName.toLowerCase();
            if (flatOutputNames.has(flatKey)) {
              skipped.push({ name: requestedPath, reason: `Flat extraction name collision: ${flatName}` });
              continue;
            }
            flatOutputNames.add(flatKey);
          }

          const normalizedPath = resolved.fileName.replaceAll("\\", "/");
          const relativePath = preserveFolders ? normalizedPath : nodePath.posix.basename(normalizedPath);
          const outputPath = resolveExportOutputPath(outputDirectory, relativePath);
          if (!outputPath) {
            skipped.push({ name: requestedPath, reason: "Invalid output path" });
            continue;
          }
          outputDirectories.add(nodePath.dirname(outputPath));

          const packKey = resolved.packPath.replaceAll("\\", "/").toLowerCase();
          const group = filesByPack.get(packKey);
          if (group) group.files.push({ requestedPath, fileName: resolved.fileName, outputPath });
          else {
            filesByPack.set(packKey, {
              pack: resolved.pack,
              packPath: resolved.packPath,
              files: [{ requestedPath, fileName: resolved.fileName, outputPath }],
            });
          }
        }

        const writeOutput = async (name: string, outputPath: string, contents: Buffer) => {
          try {
            await fs.promises.writeFile(outputPath, contents);
            writtenCount += 1;
          } catch (error) {
            errors.push(`${name}: ${error instanceof Error ? error.message : "Failed to write file"}`);
          }
        };

        const extractionStartedAt = performance.now();
        const ensureDirResults = await Promise.allSettled(
          Array.from(outputDirectories, (directory) => fsExtra.ensureDir(directory)),
        );
        for (const result of ensureDirResults) {
          if (result.status === "rejected") {
            errors.push(
              result.reason instanceof Error ? result.reason.message : "Failed to create extraction directory",
            );
          }
        }

        const maxConcurrentWrites = 8;
        const pendingWrites = new Set<Promise<void>>();
        const enqueueWrite = async (name: string, outputPath: string, contents: Buffer) => {
          const writePromise: Promise<void> = writeOutput(name, outputPath, contents).finally(() => {
            pendingWrites.delete(writePromise);
          });
          pendingWrites.add(writePromise);
          if (pendingWrites.size >= maxConcurrentWrites) {
            await Promise.race(pendingWrites);
          }
        };
        for (const group of filesByPack.values()) {
          let fileId = -1;
          try {
            fileId = fs.openSync(group.packPath, "r");
            for (const target of group.files) {
              const packedFile = findPackedFileCaseInsensitive(group.pack, target.fileName);
              if (!packedFile) {
                skipped.push({ name: target.requestedPath, reason: "File was not found in the pack" });
                continue;
              }

              try {
                let buffer = Buffer.allocUnsafe(packedFile.file_size);
                fs.readSync(fileId, buffer, 0, buffer.length, packedFile.start_pos);
                if (packedFile.is_compressed) {
                  buffer = Buffer.from(await decompressPackedPayload(buffer, packedFile.name));
                }
                await enqueueWrite(target.requestedPath, target.outputPath, buffer);
              } catch (error) {
                skipped.push({
                  name: target.requestedPath,
                  reason: error instanceof Error ? error.message : "Could not read payload",
                });
              }
            }
          } catch (error) {
            errors.push(error instanceof Error ? error.message : "Could not read visual files");
          } finally {
            if (fileId >= 0) {
              try {
                fs.closeSync(fileId);
              } catch (error) {
                console.warn("Failed to close Visuals extraction pack handle:", error);
              }
            }
          }
        }
        await Promise.all(pendingWrites);
        if (recursive) {
          console.log(
            `[Visuals isolated] wrote ${writtenCount} file(s) from ${filesByPack.size} pack(s) in ${(
              performance.now() - extractionStartedAt
            ).toFixed(0)}ms`,
          );
        }

        const error = errors.length > 0 ? errors.join("\n") : undefined;
        return { success: !error, writtenCount, skipped, ...(error ? { error } : {}) };
      } catch (error) {
        console.error("Error extracting Visuals files:", error);
        return {
          success: false,
          writtenCount,
          skipped,
          error: error instanceof Error ? error.message : "Failed to extract Visuals files",
        };
      }
    },
  );
  ipcMain.handle("selectFlowPackFile", async (event) => {
    const requestingWindow = BrowserWindow.fromWebContents(event.sender);
    try {
      const result = await showOpenDialog(requestingWindow || mainWindow || new BrowserWindow(), {
        properties: ["openFile"],
        filters: [{ name: "Pack files", extensions: ["pack"] }],
      });
      return result.canceled ? undefined : result.filePaths[0];
    } finally {
      if (requestingWindow && !requestingWindow.isDestroyed()) requestingWindow.focus();
    }
  });
  ipcMain.handle("selectFlowPackSavePath", async (event, suggestedName?: string) => {
    const requestingWindow = BrowserWindow.fromWebContents(event.sender);
    try {
      const defaultDirectory =
        appData.gamesToGameFolderPaths[appData.currentGame].dataFolder || app.getPath("documents");
      const defaultName = suggestedName?.trim() || "flows.pack";
      const result = await dialog.showSaveDialog(requestingWindow || mainWindow || new BrowserWindow(), {
        defaultPath: nodePath.join(defaultDirectory, defaultName),
        filters: [{ name: "Pack files", extensions: ["pack"] }],
      });
      if (result.canceled || !result.filePath) return undefined;
      return result.filePath.toLowerCase().endsWith(".pack") ? result.filePath : `${result.filePath}.pack`;
    } finally {
      if (requestingWindow && !requestingWindow.isDestroyed()) requestingWindow.focus();
    }
  });
  ipcMain.handle(
    "writeTextFilesToDirectory",
    async (
      event,
      baseDirectory: string,
      files: { relativePath: string; content: string }[],
    ): Promise<{ success: boolean; writtenFiles?: string[]; error?: string }> => {
      try {
        if (!baseDirectory) {
          return { success: false, error: "No output directory selected" };
        }
        if (!Array.isArray(files) || files.length === 0) {
          return { success: false, error: "No files to write" };
        }
        const resolvedBaseDirectory = nodePath.resolve(baseDirectory);
        const writtenFiles: string[] = [];
        for (const file of files) {
          const outputPath = resolveExportOutputPath(resolvedBaseDirectory, file.relativePath);
          if (!outputPath) {
            return { success: false, error: `Invalid output path: ${file.relativePath}` };
          }
          await fsExtra.ensureDir(nodePath.dirname(outputPath));
          await fs.promises.writeFile(outputPath, file.content, "utf8");
          writtenFiles.push(outputPath);
        }
        return { success: true, writtenFiles };
      } catch (error) {
        console.error("Error writing text files to directory:", error);
        return {
          success: false,
          error: error instanceof Error ? error.message : "Failed to write files",
        };
      }
    },
  );
  ipcMain.handle("createNewPack", async (event, packName: string, packDirectory: string) => {
    try {
      console.log("createNewPack:", packName, packDirectory);
      const savePath = nodePath.join(packDirectory, `${packName}.pack`);
      // Check if file already exists
      if (fsExtra.existsSync(savePath)) {
        return {
          success: false,
          error: `Pack file already exists at: ${savePath}`,
        };
      }
      // Create an empty pack file
      const created = await createMainCommands().packCreateEmpty({ path: savePath, game: appData.currentGame });
      console.log(`Pack created at: ${savePath}`);
      return { success: true, packPath: created.savedPath };
    } catch (error) {
      console.error("Error creating pack:", error);
      return {
        success: false,
        error:
          error instanceof BackendCommandError && error.code === "PACK_TARGET_EXISTS"
            ? `Pack file already exists at: ${nodePath.join(packDirectory, `${packName}.pack`)}`
            : error instanceof Error
              ? error.message
              : "Failed to create pack",
      };
    }
  });
  ipcMain.on("syncIsFeaturesForModdersEnabled", (event, isFeaturesForModdersEnabled: boolean) => {
    console.log("syncIsFeaturesForModdersEnabled:", isFeaturesForModdersEnabled);
    appData.isFeaturesForModdersEnabled = isFeaturesForModdersEnabled;
    if (!isFeaturesForModdersEnabled) appData.isCompatCheckingVanillaPacks = false;
    // Send to viewer window
    windows.viewerWindow?.webContents.send("setIsFeaturesForModdersEnabled", isFeaturesForModdersEnabled);
    windows.skillsWindow?.webContents.send("setIsFeaturesForModdersEnabled", isFeaturesForModdersEnabled);
    windows.techTreesWindow?.webContents.send("setIsFeaturesForModdersEnabled", isFeaturesForModdersEnabled);
  });
  ipcMain.on("syncModdersPrefix", (event, moddersPrefix: string) => {
    appData.moddersPrefix = moddersPrefix;
    windows.viewerWindow?.webContents.send("setModdersPrefix", moddersPrefix);
    windows.skillsWindow?.webContents.send("setModdersPrefix", moddersPrefix);
    windows.techTreesWindow?.webContents.send("setModdersPrefix", moddersPrefix);
  });
  ipcMain.on(
    "syncTreeDisplayModes",
    (
      event,
      treeDisplayModes: {
        skillTreesDisplayMode: TreeDisplayMode;
        technologyTreesDisplayMode: TreeDisplayMode;
      },
    ) => {
      appData.skillTreesDisplayMode = treeDisplayModes.skillTreesDisplayMode;
      appData.technologyTreesDisplayMode = treeDisplayModes.technologyTreesDisplayMode;

      if (treeDisplayModes.skillTreesDisplayMode !== "window" && windows.skillsWindow) {
        windows.skillsWindow.close();
      }
      if (treeDisplayModes.technologyTreesDisplayMode !== "window" && windows.techTreesWindow) {
        windows.techTreesWindow.close();
      }
    },
  );
};
