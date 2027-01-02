/**
 * Tauri entry shim. Every Tauri renderer entry (`entries/*.ts`) imports this module FIRST, so `window.api` exists
 * before the renderer code runs (ES imports execute in order). It installs:
 * - `window.api` (`tauriApi.ts`): the Electron preload type, with every unported member a placeholder;
 * - the smoke hook (`WHMM_TAURI_SMOKE`), driven by the main window's `rendererMainMounted` call.
 * It never runs in the Electron build.
 */
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { runTreeSmoke, type TreeWindowMessage } from "./tauriTreeSmoke";
import { listenInThisWindow as listen } from "./tauriListen";
import { commands } from "./tauriBindings";
import { createTauriApi } from "./tauriApi";
import { runSmoke } from "./tauriSmoke";

type BackendMessage = { name: string; payload: unknown };
type Listener = (name: string, payloadJson: string) => void;

const listeners = new Set<Listener>();
const unavailable = new Set<string>();
const errors: string[] = [];

// One Tauri listener feeds every `onBackendEvent` subscriber (and the smoke check).
void listen<BackendMessage>("backend_event", (event) => {
  const { name, payload } = event.payload;
  const json = JSON.stringify(payload);
  for (const listener of [...listeners]) listener(name, json);
}).catch((error) => errors.push(`listen backend_event: ${String(error)}`));

const subscribeBackendEvents = (callback: Listener): (() => void) => {
  listeners.add(callback);
  return () => {
    listeners.delete(callback);
  };
};

// Tauri registers a listener asynchronously. `pendingListens` lets `sendApiExists` wait for all of them.
const pendingListens = new Set<Promise<unknown>>();
const handshakeEvents: string[] = [];
const HANDSHAKE_CHANNELS = new Set(["setIsDev", "setStartArgs", "setIsAdmin", "setCanCreateSymbolicLinks"]);

const listenChannel = (channel: string, callback: (payload: unknown) => void): (() => void) => {
  const registration = listen<unknown>(channel, (event) => {
    if (HANDSHAKE_CHANNELS.has(channel)) handshakeEvents.push(channel);
    callback(event.payload);
  });
  pendingListens.add(registration);
  registration
    .catch((error) => errors.push(`listen ${channel}: ${String(error)}`))
    .finally(() => pendingListens.delete(registration));
  return () => {
    void registration.then((off) => off()).catch(() => {});
  };
};

/** Settles when no registration is pending, including ones made while waiting. */
const listenersReady = async (): Promise<void> => {
  while (pendingListens.size > 0) await Promise.allSettled([...pendingListens]);
};

const onUnavailable = (name: string, kind: string) => unavailable.add(`${kind}:${name}`);

const verifyWindowShell = async (platform: string) => {
  if (window.open("about:blank", "_blank") !== null) throw new Error("The webview opened a popup");
  await commands.appFetchModData([]);
  // Wiring only: the smoke run has no Steam worker, and each request is empty or names no listed mod.
  await commands.appWorkshopSubscribe([]);
  await commands.appWorkshopUnsubscribe("", "");
  await commands.appWorkshopDownload([], true);
  await commands.appWorkshopForceResubscribe([]);
  await commands.appWorkshopRepair([]);
  await commands.appWorkshopCancelRepair([]);
  await commands.appWorkshopPublish({ path: "", name: "", imgPath: "", tags: [], workshopId: null });
  const collectionError = await commands.appSteamCollectionLookup("invalid", false).then(() => "", String);
  if (!collectionError.includes("Steam collection id must contain decimal digits only")) {
    throw new Error(`Unexpected Steam collection lookup result: ${collectionError}`);
  }
  if (platform !== "windows") return;
  const appWindow = getCurrentWindow();
  const button = (label: string) => {
    const element = document.querySelector<HTMLButtonElement>(`#top-bar button[aria-label="${label}"]`);
    if (!element) throw new Error(`Missing title bar button: ${label}`);
    return element;
  };
  const waitFor = async (check: () => Promise<boolean>, action: string) => {
    const deadline = Date.now() + 2000;
    while (!(await check())) {
      if (Date.now() >= deadline) throw new Error(`Window did not ${action}`);
      await new Promise((resolve) => setTimeout(resolve, 40));
    }
  };
  button("Close");
  const maximize = button("Maximize or restore");
  const wasMaximized = await appWindow.isMaximized();
  maximize.click();
  await waitFor(async () => (await appWindow.isMaximized()) !== wasMaximized, "toggle maximize");
  maximize.click();
  await waitFor(async () => (await appWindow.isMaximized()) === wasMaximized, "restore its prior size");
  button("Minimize").click();
  await waitFor(() => appWindow.isMinimized(), "minimize");
  await appWindow.unminimize();
};

const smokeInfo = commands.appInfo().catch(() => undefined);

const treeWindow = (["skills", "tech_trees"] as const).find((label) => window.location.pathname.includes(`/${label}/`));
/**
 * A skills or technology window in a smoke run tells the main window what Rust sent it. The listeners are registered
 * now, before the window says it is ready; the report itself waits for `app_info`.
 */
const reportTreeWindow = () => {
  const channels: string[] = [];
  const report = (tree?: { subtype: string; index: number; requestId?: string }) => {
    const detail = { channels: [...channels], errors: errors.slice(0, 20), ...(tree ? { tree } : {}) };
    void smokeInfo.then((info) => {
      if (info?.smoke) commands.smokeWindowReport(JSON.stringify(detail)).catch(() => {});
    });
  };
  for (const channel of [
    "setStartArgs",
    "setCurrentLanguage",
    "setIsFeaturesForModdersEnabled",
    "setModdersPrefix",
    "setSkillsViewOptions",
    "setSkillsData",
  ]) {
    listenChannel(channel, (payload) => {
      channels.push(channel);
      if (channel === "setSkillsData") {
        const data = JSON.parse(payload as string) as {
          currentSubtype: string;
          currentSubtypeIndex: number;
          requestId?: string;
        };
        report({ subtype: data.currentSubtype, index: data.currentSubtypeIndex, requestId: data.requestId });
      } else if (channel === "setModdersPrefix" && treeWindow === "tech_trees") report();
    });
  }
};

/** A table of the smoke pack, as the viewer tree names it (without the `_tables` suffix). */
const SMOKE_TABLE = "main_units";

/** A viewer window in a smoke run tells the main window once its tree shows DB tables. */
const reportViewerWindow = async () => {
  if (!(await smokeInfo)?.smoke) return;
  const timer = setInterval(() => {
    const shown = document.querySelector('[data-testid="pack-tables-tree"]')?.textContent ?? "";
    if (!shown.includes(SMOKE_TABLE)) return;
    clearInterval(timer);
    commands.smokeWindowReport(JSON.stringify({ channels: [], errors: errors.slice(0, 20), shown })).catch(() => {});
  }, 100);
};

/** Opens a fixture pack in the viewer, whose tree must show its tables: the pack's data has to reach the window. */
const verifyViewer = async (packPath: string) => {
  const api = window.api;
  if (!api) throw new Error("Missing app API");
  let shown = false;
  const off = await listen<{ label: string; detail?: string }>("smoke_window", ({ payload }) => {
    if (payload.label === "viewer" && payload.detail?.includes(SMOKE_TABLE)) shown = true;
  });
  try {
    api.requestOpenModInViewer(packPath);
    const deadline = Date.now() + 20_000;
    while (!shown) {
      if (Date.now() >= deadline) throw new Error("The viewer window did not show the pack's tables");
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
  } finally {
    off();
  }
};

/**
 * One copy to data and one clean on the smoke run's own folders. The content folder is the game's
 * `..\..\workshop\content\<id>`; nothing runs unless the app reports both folders inside the smoke folder.
 */
const verifyModActions = async (api: NonNullable<Window["api"]>, gameFolder: string, contentFolders: string[]) => {
  const content = gameFolder.replace(/common[\\/][^\\/]+$/, "workshop\\content\\1142710");
  const same = (first: string, second: string) => first.toLowerCase() === second.toLowerCase();
  const dataFolder = await api.getDataFolder();
  if (!dataFolder?.toLowerCase().startsWith(gameFolder.toLowerCase()) || !contentFolders.some((f) => same(f, content)))
    throw new Error(`The smoke folders are not in use (data ${dataFolder}, content ${contentFolders.join()})`);
  const added: string[] = [];
  const removed: string[] = [];
  api.addMod((_event, mod) => added.push(mod.path));
  api.removeMod((_event, path) => removed.push(path));
  await listenersReady();
  const copy = `${gameFolder}\\data\\smoke_mod.pack`;
  const until = async (check: () => boolean, what: string) => {
    const deadline = Date.now() + 15000;
    while (!check()) {
      if (Date.now() >= deadline) throw new Error(`The data folder watcher did not report ${what}`);
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
  };
  api.copyToData([`${content}\\123\\smoke_mod.pack`]);
  await until(() => added.some((path) => same(path, copy)), "the copied pack");
  api.cleanData();
  await until(() => removed.some((path) => same(path, copy)), "the cleaned pack");
};

const verifyTreeWindows = async (saveDirectory: string) => {
  const api = window.api;
  if (!api) throw new Error("Missing app API");
  const messages: TreeWindowMessage[] = [];
  const off = await listen<{ label: string; closed?: boolean; detail?: string }>("smoke_window", (event) => {
    const { label, closed, detail } = event.payload;
    messages.push({ label, closed, detail: detail ? JSON.parse(detail) : undefined });
  });
  const contentFolders: string[] = [];
  api.setContentFolder((_event, folder) => contentFolders.push(folder));
  try {
    await listenersReady();
    await commands.smokeUseGameFolder();
    if (navigator.userAgent.includes("Windows")) await verifyModActions(api, saveDirectory, contentFolders);
    await runTreeSmoke({
      api,
      setDisplayModes: (mode) => commands.appSyncTreeDisplayModes(mode, mode),
      messages: () => messages,
      saveDirectory,
    });
  } finally {
    off();
  }
};

const verifyT5 = async (onnxPack: string, platform: string) => {
  const api = window.api;
  if (!api) throw new Error("Missing app API");
  if (platform === "windows") {
    const inspection = await api.inspectOnnxFlowPack({
      packPath: onnxPack,
      mode: "standalone",
      rootTableName: "land_units_tables",
      standaloneModelPath: "onnx_models/land_units__hit_points.onnx",
    });
    if (!inspection.success || !inspection.outputs?.length)
      throw new Error(inspection.error ?? "ONNX inspection found no outputs");
  }
  const graph = await api.executeNodeGraph({ nodes: [], connections: [] });
  if (graph.error !== "No starting nodes found in the graph")
    throw new Error(graph.error ?? "Manual flow answered unexpectedly");
  const packPath = onnxPack.replace(/\.pack$/i, "-flows.pack");
  const saved = await api.saveFlowToPack(packPath, "smoke", '{"name":"whmm-smoke-flow"}');
  if (!saved.success) throw new Error(saved.error ?? "Flow pack save failed");
  const flows = await api.getFlowFilesFromPack(packPath);
  if (!flows.flowFiles?.some((file) => file.content.includes("whmm-smoke-flow")))
    throw new Error("Saved flow could not be reopened");
  const existing = await api.saveFlowToPack(packPath, "SMOKE", "{}", false);
  if (!existing.alreadyExists) throw new Error("Flow overwrite was not refused");
  const search = await api.runGlobalSearch({
    searchId: "tauri-smoke",
    query: "whmm-smoke-flow",
    caseSensitive: true,
    regex: false,
    kinds: { db: false, loc: false, text: true, rigidModel: false },
    sources: [{ kind: "pack", path: packPath }],
  });
  if (!search.success || search.counts.text !== 1)
    throw new Error(search.error ?? "Global Search could not find the saved flow");
  // The smoke run checks the unit painter on Windows only.
  if (platform === "windows") await verifyPainter(api, onnxPack.replace(/\.pack$/i, "-painter.pack"));
};

/** A project-only painter save and reopen: binary IPC both ways and the ordered calls, without an asset host. */
const verifyPainter = async (api: NonNullable<Window["api"]>, packPath: string) => {
  const rgbaBytes = new Uint8Array(64 * 64 * 4).fill(7);
  const texture = {
    sourceVirtualPath: "variantmeshes\\smoke\\smoke.dds",
    width: 64,
    height: 64,
    tiles: [{ key: 0, rgbaBytes }],
  };
  const layer = { id: "l", name: "Smoke", visible: true, opacity: 1, textures: [texture] };
  const asset = "variantmeshes\\variantmeshdefinitions\\smoke.variantmeshdefinition";
  const saved = await api.exportUnitPainterTextures(
    asset,
    [],
    [],
    [],
    { activeLayerId: "l", layers: [layer] },
    packPath,
  );
  if (!saved.success) throw new Error(saved.error ?? "Painter project save failed");
  const opened = await api.openUnitPainterProject(packPath);
  const bytes: unknown = opened.project?.layers[0]?.textures[0]?.tiles[0]?.rgbaBytes;
  if (!(bytes instanceof Uint8Array) || bytes.length !== rgbaBytes.length || bytes.some((value) => value !== 7))
    throw new Error(opened.error ?? "Painter project did not reopen with its pixels");
  await api.releaseVisualsModelPreview("smoke");
};

let smokeStarted = false;
const startSmoke = async () => {
  const info = await smokeInfo;
  if (smokeStarted || !info?.smoke || !window.location.pathname.includes("/main_window")) return;
  smokeStarted = true;
  const smokeOnnxPack = info.smokeOnnxPack;
  const pong = new Promise<void>((resolve) => {
    const off = subscribeBackendEvents((name) => {
      if (name === "smoke_pong") {
        off();
        resolve();
      }
    });
  });
  await runSmoke({
    appInfo: () => commands.appInfo(),
    ping: () => commands.smokePing(),
    pong,
    report: (report) => commands.smokeReport(report),
    unavailableMembers: () => [...unavailable].sort(),
    errors: () => errors.slice(0, 20),
    handshakeEvents: () => [...handshakeEvents],
    pathname: window.location.pathname,
    verifyShell: () => verifyWindowShell(info.platform),
    ...(smokeOnnxPack ? { verifyT5: () => verifyT5(smokeOnnxPack, info.platform) } : {}),
    ...(smokeOnnxPack ? { verifyViewer: () => verifyViewer(smokeOnnxPack) } : {}),
    ...(info.smokeGameDir ? { verifyTrees: () => verifyTreeWindows(info.smokeGameDir as string) } : {}),
    settle: () => new Promise((resolve) => setTimeout(resolve, 1500)),
  });
};

/** Uncaught renderer errors also go to the app log file (main.log), where electron-log's renderer errors would be. */
const logRendererError = (message: string) => {
  errors.push(message);
  commands.rendererLog("error", message).catch(() => {});
};

window.addEventListener("error", (e) => logRendererError(`error: ${e.message} (${e.filename}:${e.lineno})`));
window.addEventListener("unhandledrejection", (e) => {
  const message = e.reason instanceof Error ? e.reason.message : String(e.reason);
  // The "not available" rejections are expected (and listed separately).
  if (!message.includes("is not available in the Tauri build yet")) logRendererError(`unhandledrejection: ${message}`);
});

if (window.location.pathname.includes("/viewer/")) void reportViewerWindow();

// While a guard is set, a request to close the window goes to it. Every close listener has to check it: Tauri destroys
// the window after each one that does not prevent the close.
let closeGuard: (() => void) | undefined;

const listenForClose = (callback?: () => void) => {
  let off: (() => void) | undefined;
  let disposed = false;
  void getCurrentWindow()
    .onCloseRequested((event) => {
      if (closeGuard) {
        event.preventDefault();
        closeGuard();
      } else callback?.();
    })
    .then((unlisten) => {
      if (disposed) unlisten();
      else off = unlisten;
    })
    .catch((error) => errors.push(`close listener: ${String(error)}`));
  return () => {
    disposed = true;
    off?.();
  };
};

window.api = createTauriApi(
  {
    subscribeBackendEvents,
    onUnavailable,
    listenChannel,
    listenersReady,
    onWindowCloseRequested: listenForClose,
    guardWindowClose: (onCloseAttempt) => {
      closeGuard = onCloseAttempt;
      const off = listenForClose();
      return () => {
        if (closeGuard === onCloseAttempt) closeGuard = undefined;
        off();
      };
    },
    closeWindow: () => {
      closeGuard = undefined;
      void getCurrentWindow()
        .close()
        .catch((error) => logRendererError(String(error)));
    },
    commands: {
      ...commands,
      // Binary bodies: not expressible in the generated bindings.
      appAssetHostPainterExport: (frame, ordinal) =>
        invoke("app_asset_host_painter_export", frame, { headers: { "x-whmm-ordinal": String(ordinal) } }),
      // The fallback IPC (`postMessage`) answers binary results as number arrays.
      appAssetHostPainterOpen: async (packPath) => {
        const data = await invoke<ArrayBuffer | number[]>("app_asset_host_painter_open", { packPath });
        return data instanceof ArrayBuffer ? data : new Uint8Array(data).buffer;
      },
    },
    onError: (message) => errors.push(message),
  },
  {
    rendererMainMounted: () => {
      commands.appRendererMainMounted().catch((error) => errors.push(`rendererMainMounted: ${String(error)}`));
      void startSmoke().catch((error) => errors.push(`smoke: ${String(error)}`));
    },
  },
);
if (treeWindow) reportTreeWindow();
// `object-hash`'s prebuilt bundle reads a global `require` while it loads (and never gets further with it here).
(window as unknown as { require: unknown }).require = (moduleName: string) => {
  throw new Error(`Cannot find module '${moduleName}' in the Tauri build`);
};

// External links go through a command. A native new-window request, even a denied one, leaves WebView2's next request
// of Tauri's IPC protocol unanswered, and Tauri then keeps to its `postMessage` IPC, which cannot carry large bodies.
const openExternal = (url: string) => {
  if (/^https?:/i.test(url)) commands.appOpenExternalUrl(url).catch((error) => logRendererError(String(error)));
};
window.open = (url) => {
  if (url) openExternal(new URL(url, window.location.href).href);
  return null;
};
const openClickedLink = (event: MouseEvent) => {
  // A middle click, or Ctrl/Shift with a click, asks for a new window on any link.
  const newWindow = event.type === "auxclick" ? event.button === 1 : event.ctrlKey || event.shiftKey;
  if (event.defaultPrevented || (event.type === "auxclick" && !newWindow)) return;
  const link = event.target instanceof Element ? event.target.closest<HTMLAnchorElement>("a[href]") : null;
  if (!link || (link.target !== "_blank" && !newWindow)) return;
  event.preventDefault();
  openExternal(link.href);
};
document.addEventListener("click", openClickedLink);
document.addEventListener("auxclick", openClickedLink);

// Every window is undecorated on Windows and Linux: the top bar draws its buttons.
if (/Windows|Linux/.test(navigator.userAgent)) {
  const appWindow = getCurrentWindow();
  window.whmmWindowControls = {
    minimize: () => void appWindow.minimize().catch((error) => logRendererError(String(error))),
    toggleMaximize: () => void appWindow.toggleMaximize().catch((error) => logRendererError(String(error))),
    close: () => void appWindow.close().catch((error) => logRendererError(String(error))),
  };
}
