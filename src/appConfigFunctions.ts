import { app } from "electron";
import * as nodePath from "path";
import appData from "./appData";
import { version } from "../package.json";
import { buildAppConfig, cacheAcceptedGameConfig } from "./config/buildAppConfig";
import { migrateAppConfig } from "./config/migrateAppConfig";
import { backUpInvalidConfig, copyIfAbsent, errorMessage, readConfigFile, writeFileSafely } from "./config/appConfigIo";

// Last config the app accepted (from disk at startup, or from a renderer save). Only the "previous config had
// mods" guard reads it, so it keeps its old meaning: it moves forward when a save is accepted, not when it lands.
let lastAcceptedConfig: AppConfig | undefined;
// Last JSON known to be on disk. Only a successful write updates it, so a payload that failed to write is never
// skipped as "unchanged".
let lastWrittenJson: string | undefined;
let pendingJson: string | undefined;
let hasWrittenVersionBackup = false;
let hasHandledPrePortBackup = false;
let userDataConfigReadOk = false;
let writesBlockedReason: string | undefined;
let reportedFailureStreak = false;
let lastRoundFailed = false;
let requestedWriteRevision = 0;
let completedWriteRevision = 0;
let activeWritePromise: Promise<void> | undefined;
let reportError: ((messages: string[]) => void) | undefined;

const configFileName = "config.json";

/** Delays between retries of a failed write: one attempt plus one retry per entry. Tests shorten it. */
export const configIoSettings = { retryDelaysMs: [100, 300, 1000] };

/** The only place the config folders come from. */
const getConfigDirs = () => ({
  userData: app.getPath("userData"),
  exeDir: nodePath.dirname(app.getPath("exe")),
});

export function setAppConfigErrorReporter(reporter: ((messages: string[]) => void) | undefined) {
  reportError = reporter;
}

export function setStartingConfig(startingConfig: AppConfig) {
  lastAcceptedConfig = startingConfig;
  lastWrittenJson = JSON.stringify(startingConfig);
}

/** Stops every later config save of this session. Restarting the app clears it. */
export const blockAppConfigWrites = (reason: string) => {
  writesBlockedReason = reason;
};

export const areAppConfigWritesBlocked = () => writesBlockedReason != null;

const persistConfigSnapshot = async (stringifiedData: string) => {
  // the per-version backup is a rollback copy of what this app version last wrote, so one per run is
  // enough - writing it on every save doubled the file writes for no extra safety
  const backupVersionConfigName = `config_backup_v${version}.json`;
  const isWritingVersionBackup = !hasWrittenVersionBackup;
  const { userData, exeDir } = getConfigDirs();
  const configFilePath = nodePath.join(userData, configFileName);

  // Rollback copy of the config the previous app version left, taken once, before this run's first write. It is
  // never overwritten, so it keeps the oldest readable config.
  if (!hasHandledPrePortBackup) {
    hasHandledPrePortBackup = true;
    if (userDataConfigReadOk) {
      try {
        await copyIfAbsent(configFilePath, nodePath.join(userData, "config_backup_pre_rust.json"));
      } catch (error) {
        console.error("Failed to write config_backup_pre_rust.json:", error);
      }
    }
  }

  if (isWritingVersionBackup) {
    try {
      await writeFileSafely(nodePath.join(userData, backupVersionConfigName), stringifiedData);
    } catch (error) {
      // A rollback copy must not stop the real save.
      console.error("Failed to write the version config backup:", error);
    }
  }
  await writeFileSafely(configFilePath, stringifiedData);
  if (isWritingVersionBackup) hasWrittenVersionBackup = true;

  if (process.platform === "win32") {
    // Keep the legacy executable-directory copy for Windows installs that depend on it. Unix packages normally
    // live below /opt or /usr and should write only to userData. It is best effort.
    try {
      if (isWritingVersionBackup) {
        await writeFileSafely(nodePath.join(exeDir, backupVersionConfigName), stringifiedData);
      }
      await writeFileSafely(nodePath.join(exeDir, configFileName), stringifiedData);
    } catch (err) {
      console.log(err);
    }
  }
};

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/** One round of attempts. Returns whether the data landed. */
const writeWithRetries = async (stringifiedData: string): Promise<boolean> => {
  const delays = configIoSettings.retryDelaysMs;
  for (let attempt = 0; attempt <= delays.length; attempt++) {
    if (writesBlockedReason) return false;
    try {
      await persistConfigSnapshot(stringifiedData);
      return true;
    } catch (error) {
      console.error(`Failed to write app config (attempt ${attempt + 1}):`, error);
      if (attempt === delays.length) {
        if (!reportedFailureStreak) {
          reportedFailureStreak = true;
          try {
            reportError?.([
              `Could not save the app config: ${errorMessage(error)}. Changes are kept and will be retried.`,
            ]);
          } catch (reportFailure) {
            console.error(reportFailure);
          }
        }
        return false;
      }
      await sleep(delays[attempt]);
    }
  }
  return false;
};

const processConfigWriteQueue = () => {
  if (activeWritePromise) return activeWritePromise;

  let roundFailed = false;
  lastRoundFailed = false;
  activeWritePromise = (async () => {
    while (completedWriteRevision < requestedWriteRevision && !writesBlockedReason) {
      const revisionToWrite = requestedWriteRevision;
      const stringifiedData = pendingJson;
      if (stringifiedData == undefined) break;

      if (!(await writeWithRetries(stringifiedData))) {
        // keep the save pending: the next writeAppConfig or flushAppConfigWrites tries again
        roundFailed = true;
        lastRoundFailed = true;
        break;
      }

      reportedFailureStreak = false;
      completedWriteRevision = revisionToWrite;
      lastWrittenJson = stringifiedData;
      if (completedWriteRevision === requestedWriteRevision) pendingJson = undefined;
    }
  })().finally(() => {
    activeWritePromise = undefined;
    if (!roundFailed && !writesBlockedReason && completedWriteRevision < requestedWriteRevision) {
      void processConfigWriteQueue();
    }
  });

  return activeWritePromise;
};

export const hasPendingAppConfigWrites = () =>
  !writesBlockedReason && (completedWriteRevision < requestedWriteRevision || activeWritePromise != null);

/** One round of attempts for what is pending (and anything that arrives meanwhile). Does not loop on a permanent failure. */
export const flushAppConfigWrites = async () => {
  const hadActiveRound = activeWritePromise != null;
  while (activeWritePromise) await activeWritePromise;
  // a round that was already running and failed counts as this call's round
  if (hadActiveRound && lastRoundFailed) return;
  if (completedWriteRevision < requestedWriteRevision && !writesBlockedReason) await processConfigWriteQueue();
};

export function writeAppConfig(payload: ConfigSavePayload) {
  if (!appData.hasReadConfig) {
    return;
  }

  const toWrite = buildAppConfig(payload);

  // don't overwrite a config that had mods with one that has none - mods likely haven't populated yet
  const currentGameMods = toWrite.games[toWrite.currentGame]?.currentPreset.mods;
  const previousMods = lastAcceptedConfig?.games[toWrite.currentGame]?.currentPreset.mods;
  if ((!currentGameMods || currentGameMods.length === 0) && previousMods && previousMods.length > 0) {
    console.log("skipping config write: current preset has no mods but previous config did");
    return;
  }

  // Game switches read from this cache instead of re-reading config.json. Update it only after the
  // same safety guards that protect the on-disk config have accepted the renderer payload.
  cacheAcceptedGameConfig(payload, toWrite);
  lastAcceptedConfig = toWrite;

  // The config on disk could not be read (or its backup failed): it may hold data this session never saw, so
  // nothing is written until the next start.
  if (writesBlockedReason) return;

  // stringify once and compare the strings: this replaces a deep clone plus a deep equality check
  // over the whole config, and the result is exactly what gets written to disk. The comparison is against the
  // newest payload that is still waiting to land, else the last one that did.
  const stringified = JSON.stringify(toWrite);
  if (stringified === (pendingJson ?? lastWrittenJson)) {
    // an identical payload that failed to write earlier is retried by this save
    if (pendingJson != null) void processConfigWriteQueue();
    return;
  }

  pendingJson = stringified;
  requestedWriteRevision += 1;
  void processConfigWriteQueue();
}

export type AppConfigReadResult =
  | { status: "ok"; config: AppConfig; path: string }
  | { status: "missing" }
  /** Read failed (not ENOENT), or an invalid file could not be backed up. Saves are blocked. */
  | { status: "unreadable"; path: string; error: string }
  /** Read fine but not valid JSON / not migratable. The bad file was copied to `backupPath`; saves work. */
  | { status: "invalid"; path: string; error: string; backupPath: string };

/**
 * Reads and classifies the config. The exe-directory copy is used only when the userData file is missing.
 * Unreadable results (and an invalid file whose backup failed) block every save of this session.
 */
export async function readAppConfig(): Promise<AppConfigReadResult> {
  const { userData, exeDir } = getConfigDirs();
  const userDataPath = nodePath.join(userData, configFileName);
  let configPath = userDataPath;
  let read = await readConfigFile(userDataPath);
  if (read.status === "missing") {
    configPath = nodePath.join(exeDir, configFileName);
    read = await readConfigFile(configPath);
  }

  if (read.status === "missing") return { status: "missing" };
  if (read.status === "unreadable") {
    const error = errorMessage(read.error);
    blockAppConfigWrites(`${configPath} is unreadable: ${error}`);
    return { status: "unreadable", path: configPath, error };
  }

  console.log("read app config from:", configPath);

  let config: AppConfig;
  try {
    config = migrateAppConfig(JSON.parse(read.data));
  } catch (err) {
    const error = errorMessage(err);
    try {
      const backupPath = await backUpInvalidConfig(configPath);
      return { status: "invalid", path: configPath, error, backupPath };
    } catch (backupError) {
      const message = `${error}; backing it up failed: ${errorMessage(backupError)}`;
      blockAppConfigWrites(`${configPath} is invalid and could not be backed up: ${message}`);
      return { status: "unreadable", path: configPath, error: message };
    }
  }

  userDataConfigReadOk = configPath === userDataPath;
  return { status: "ok", config, path: configPath };
}
