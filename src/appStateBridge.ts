// Electron main only. Wires the Rust-owned app state (`native/crates/whmm-backend/src/app`) into the main process:
// the first snapshot, the delta subscription for the `appData` mirror, the log file writer, and the TypeScript-side
// reactions that still depend on unported code (game started/stopped). The logic itself is in Rust.
import electronLog from "electron-log/main";
import { app } from "electron";
import appData from "./appData";
import * as nodePath from "node:path";
import i18n from "./configs/i18next.config";
import { refreshMainLoadOrderRules } from "./mainLoadOrderRules";
import { applyAppStateDeltaJson, subscribeAppStateMirror } from "./appStateMirror";
import { wireAppStateEvents } from "./appStateEvents";
import { getMainBackend } from "./backend/main";

const HEADER_SENTINEL = "\u0001HDR";

interface LoggedMessage {
  data: unknown[];
  level: string;
  date?: Date;
}

type TransformFn = (arguments_: {
  data: unknown[];
  logger?: unknown;
  message?: unknown;
  transport?: unknown;
}) => unknown;

/**
 * The text electron-log's file transport would write after its header: its own transforms (styles removed, first
 * strings joined, objects inspected) with the header step replaced by a sentinel that is cut off again, so Rust only
 * stamps the line. Falls back to joining the arguments when the transform list does not look as expected.
 */
export const createLogTextFormatter = (
  transforms: readonly unknown[] | undefined,
  transport: unknown,
): ((message: LoggedMessage) => string) => {
  const functions = (transforms ?? []).filter((item): item is TransformFn => typeof item === "function");
  const hasFormat = functions.some((item) => item.name === "format");
  if (!hasFormat) {
    return (message) => message.data.map((item) => (typeof item === "string" ? item : String(item))).join(" ");
  }
  const steps = functions.map((item): TransformFn =>
    item.name === "format" ? ({ data }) => [HEADER_SENTINEL, ...data] : item,
  );
  return (message) => {
    let data: unknown = message.data;
    for (const step of steps) data = step({ data: data as unknown[], logger: electronLog, message, transport });
    const text = typeof data === "string" ? data : Array.isArray(data) ? data.join(" ") : String(data);
    return text.startsWith(HEADER_SENTINEL) ? text.slice(HEADER_SENTINEL.length).replace(/^ /, "") : text;
  };
};

/** Sends electron-log's records (main `console.*` and the renderers' forwarded logs) to the Rust log file writer. */
const installLogWriter = (write: (level: string, atMs: number, text: string) => void) => {
  const fileTransport = electronLog.transports.file;
  const formatText = createLogTextFormatter(fileTransport.transforms, fileTransport);
  const transport = Object.assign(
    (message: LoggedMessage) => {
      write(message.level, (message.date ?? new Date()).getTime(), formatText(message));
    },
    { level: "silly" },
  );
  // One writer for main.log: Rust's. electron-log stays the capture layer (console patch, renderer forwarding).
  fileTransport.level = false;
  (electronLog.transports as unknown as Record<string, unknown>).rust = transport;
};

export interface AppStateHooks {
  isDev: boolean;
}

/** The reactions of unported TypeScript to a state change that need no handler state. */
const reactToMirrorChanges: Parameters<typeof subscribeAppStateMirror>[0] = (changes) => {
  if (
    changes.loadOrderRules ||
    changes.disabledModLoadOrderRules ||
    changes.loadOrderRuleDisabledPacks ||
    changes.modLoadOrderRules ||
    changes.allMods
  ) {
    refreshMainLoadOrderRules();
  }
  if (changes.currentLanguage) void i18n.changeLanguage(changes.currentLanguage);
};

/**
 * Starts the Rust app state for this process: first snapshot into the mirror and the log writer. Returns false
 * (and leaves electron-log's own file transport on) when the addon is unavailable.
 */
export const startAppState = (hooks: AppStateHooks): boolean => {
  let backend;
  try {
    backend = getMainBackend();
  } catch (error) {
    console.error("The Rust app state is unavailable:", error);
    return false;
  }
  wireAppStateEvents();
  subscribeAppStateMirror(reactToMirrorChanges);
  const snapshot = backend.appStateInit(
    JSON.stringify({
      isDev: hooks.isDev,
      appVersion: app.getVersion(),
      userDataDir: app.getPath("userData"),
      exeDir: nodePath.dirname(app.getPath("exe")),
      resourcesDir: process.resourcesPath ?? "",
      appPath: app.getAppPath(),
      isPackaged: app.isPackaged,
      startArgs: process.argv.slice(1),
      osLocale: app.getLocale(),
      externalHooks: true,
      // The bundled schema files (`getSchemaFilePath` in `schema.ts` joins the same folder).
      schemaDir: nodePath.join(__dirname, "../schema"),
      // Electron serves asset URLs on the `whmm` scheme (`whmm://<host>/<path>`): no base.
      assetUrlBase: "",
    }),
  );
  applyAppStateDeltaJson(snapshot);
  installLogWriter((level, atMs, text) => backend.appLogWrite(level, atMs, text));
  return true;
};
