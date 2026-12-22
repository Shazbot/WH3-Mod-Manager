// Opt-in real-data comparison of the five backend-built features, the campaign map and the global search before and
// after the vanilla index fix (e0a4dd4c against its successor). Skipped unless WHMM_FIDELITY=1 AND WHMM_IDXFIX_MODE is
// set. Read-only against the game, Workshop and the real userData; everything the app writes goes to a fresh temp userData.
//
// The same file runs on both versions and only uses what exists in both:
//   * WHMM_IDXFIX_MODE=dump: REFERENCE side. Drives the real IPC handlers, plans the calls from its own lists and writes
//     every complete answer to WHMM_IDXFIX_DIR (`<feature>.json.gz`, `inputs.json`, `plan.json`, `report.json`).
//   * WHMM_IDXFIX_MODE=compare: NEW side. Replays exactly the planned calls from WHMM_IDXFIX_REF and compares every
//     complete answer. A difference fails the test and names the exact path and both values; nothing is sorted, dropped
//     or loosened. The comparison itself is proved to fail on a changed value for every feature.
//   * WHMM_IDXFIX_SET=none|mods14 (no mods / the 14 profiling mods), WHMM_IDXFIX_LABEL=<text for the report>.
// A fresh userData is made; the vanilla pack index is built and saved first, then a NEW session (fresh modules) on the same
// userData runs every call, and the arguments Rust received are recorded (the index path, the identity, `degraded`).
import * as fs from "node:fs";
import * as os from "node:os";
import { createHash } from "node:crypto";
import * as path from "node:path";
import * as zlib from "node:zlib";
import { describe, expect, it, vi } from "vitest";

import { GAME_DIR, DEFAULT_MODS, resolveCompatPackPaths } from "./helpers/compatPacks";
import { asWritable } from "./helpers/writableAppData";
import { syncRustAppState } from "./helpers/rustAppState";

interface RecordedCommand {
  name: string;
  hasIndexPath: boolean;
  hasIdentity: boolean;
  cacheOnly: boolean;
  /** The scalar top-level fields of a build or map result (`degraded`, `ready`, `source`, ...; the reference has fewer). */
  fields: Record<string, boolean | string | number>;
}
const state = vi.hoisted(() => ({
  userData: "",
  handlers: new Map<string, (...args: unknown[]) => unknown>(),
  listeners: new Map<string, (...args: unknown[]) => unknown>(),
  commands: [] as RecordedCommand[],
}));

vi.mock("electron", () => {
  const stub = (): unknown =>
    new Proxy(function () {}, {
      get: (_target, property) => (property === "then" ? undefined : stub()),
      apply: () => undefined,
      construct: () => ({}),
    });
  return {
    app: {
      getPath: (name: string) => (name === "userData" ? state.userData : path.join(state.userData, name)),
      getVersion: () => "0.0.0",
      getName: () => "wh3mm",
      getAppPath: () => process.cwd(),
      getLocale: () => "en-US",
      isPackaged: false,
      on: () => undefined,
      once: () => undefined,
      whenReady: () => Promise.resolve(),
      setAppUserModelId: () => undefined,
    },
    ipcMain: {
      removeHandler: (channel: string) => state.handlers.delete(channel),
      handle: (channel: string, fn: (...args: unknown[]) => unknown) => state.handlers.set(channel, fn),
      removeAllListeners: (channel: string) => state.listeners.delete(channel),
      on: (channel: string, fn: (...args: unknown[]) => unknown) => state.listeners.set(channel, fn),
      once: (channel: string, fn: (...args: unknown[]) => unknown) => state.listeners.set(channel, fn),
    },
    BrowserWindow: Object.assign(stub() as object, { getAllWindows: () => [], getFocusedWindow: () => null }),
    clipboard: stub(),
    dialog: stub(),
    shell: stub(),
    screen: stub(),
    Menu: stub(),
    net: stub(),
    session: stub(),
    protocol: stub(),
    nativeImage: stub(),
    powerMonitor: stub(),
    safeStorage: stub(),
    default: {},
  };
});
vi.unmock("../src/packsDataLoader");
vi.mock("electron-is-dev", () => ({ default: false }));
vi.mock("electron-log/main", () => {
  const log = Object.assign(() => undefined, {
    initialize: () => undefined,
    transports: { file: {}, console: {} },
    errorHandler: { startCatching: () => undefined },
    functions: {},
    scope: () => log,
    info: () => undefined,
    warn: () => undefined,
    error: () => undefined,
    debug: () => undefined,
    log: () => undefined,
  });
  return { default: log };
});
// Records what Rust is handed: the index (a path on e0a4dd4c, an identity and a path after the fix) and `degraded`.
vi.mock("../src/backend/native", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../src/backend/native")>();
  return {
    ...actual,
    createNativeBackend: (...params: Parameters<typeof actual.createNativeBackend>) => {
      const backend = actual.createNativeBackend(...params);
      const command = async (name: string, args: string, requestId: string | null) => {
        const parsed = JSON.parse(args ?? "{}") ?? {};
        const holder = parsed.build ?? parsed;
        const entry: RecordedCommand = {
          name,
          hasIndexPath: !!(holder.vanillaPackIndexPath ?? holder.vanillaPackIndex?.path),
          hasIdentity: !!holder.vanillaPackIndex?.identity,
          cacheOnly: !!parsed.cacheOnly,
          fields: {},
        };
        const json = await backend.command(name, args, requestId);
        if (name.endsWith("_build") || name === "esf_map") {
          const result = JSON.parse(json);
          for (const [key, value] of Object.entries(result)) {
            if (key === "signature" || key === "payloadJson") continue;
            if (
              typeof value === "boolean" ||
              typeof value === "number" ||
              (typeof value === "string" && value.length <= 40)
            )
              entry.fields[key] = value;
          }
        }
        state.commands.push(entry);
        return json;
      };
      return new Proxy(backend, {
        get: (target, property) => {
          if (property === "command") return command;
          const value = Reflect.get(target, property);
          return typeof value === "function" ? value.bind(target) : value;
        },
      });
    },
  };
});

const env = process.env;
const MODE = env.WHMM_IDXFIX_MODE;
const enabled = env.WHMM_FIDELITY === "1" && (MODE === "dump" || MODE === "compare");
const describeFidelity = enabled ? describe : describe.skip;
const SET = env.WHMM_IDXFIX_SET ?? "none";
const OUT = env.WHMM_IDXFIX_DIR ?? "";
const REF = env.WHMM_IDXFIX_REF ?? "";
const LABEL = env.WHMM_IDXFIX_LABEL ?? "";

// -- results ------------------------------------------------------------------------------------------------------------

type Feature = "skills" | "tech" | "unitViewer" | "ancillaries" | "buildings" | "map" | "search";
const FEATURES: Feature[] = ["skills", "tech", "unitViewer", "ancillaries", "buildings", "map", "search"];
interface Call {
  id: string;
  /** The answer as text (`__undefined__` for undefined). */
  text: string;
}
type Dump = Record<Feature, Call[]>;
type Plan = Record<string, unknown>;

const asText = (answer: unknown): string =>
  answer === undefined ? "__undefined__" : typeof answer === "string" ? answer : JSON.stringify(answer);
const gzWrite = (file: string, value: unknown) =>
  fs.writeFileSync(file, zlib.gzipSync(Buffer.from(JSON.stringify(value))));
const gzRead = (file: string) => JSON.parse(zlib.gunzipSync(fs.readFileSync(file)).toString("utf8"));

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const sizeOf = (value: unknown) =>
  Array.isArray(value) ? value.length : isObject(value) ? Object.keys(value).length : 0;
const tilesOf = (view: any) =>
  (view?.bands ?? []).reduce(
    (n: number, band: any) =>
      n + (band.columns ?? []).reduce((m: number, column: any) => m + (column.tiles?.length ?? 0), 0),
    0,
  );

/**
 * Why an answer carries no data of its main kind (undefined: it has data). Decided by what the answer contains, per call
 * type: a search without results, a `cai` answer without rows, a technology tree without nodes, a Skills tree without
 * skills, a Buildings view without tiles, a catalog, details, parts or the map without their main data.
 */
const emptyReason = (feature: Feature, id: string, text: string): string | undefined => {
  if (text === "__undefined__") return "undefined";
  if (text.startsWith("__error__")) return "error";
  let value: any;
  try {
    value = JSON.parse(text);
  } catch {
    return text === "" ? "empty text" : undefined;
  }
  if (value === null) return "null";
  if (isObject(value) && value.success === false) return "success false";
  const has = (condition: unknown, what: string) => (condition ? undefined : `no ${what}`);
  switch (feature) {
    case "skills":
      return id === "editor data" ? has(sizeOf(value.allSkills), "skills") : has(sizeOf(value.currentSkills), "skills");
    case "tech":
      if (id === "node sets") return has(sizeOf(value), "node sets");
      if (id === "catalog") return has(sizeOf(value.allTechnologies), "technologies");
      return has(sizeOf(value.nodes), "nodes");
    case "unitViewer":
      if (id === "catalog") return has(sizeOf(value.groups), "groups");
      if (id === "parts") return has(sizeOf(value.units), "units");
      return has(sizeOf(value.unit), "unit");
    case "ancillaries":
      return id === "catalog"
        ? has(sizeOf(value.catalog?.ancillaries), "ancillaries")
        : has(value.detail?.key, "detail");
    case "buildings":
      if (id === "catalog") return has(sizeOf(value.catalog?.chainKeys), "chains");
      if (id.startsWith("view")) return has(tilesOf(value.view), "tiles");
      return has(
        Object.values(value.rowsByTable ?? {}).reduce((n: number, rows) => n + sizeOf(rows), 0),
        "rows",
      );
    case "map":
      return has(sizeOf(value.map?.areas) && sizeOf(value.map?.factions), "areas and factions");
    case "search":
      return has(sizeOf(value.results), "results");
  }
};

/**
 * The only normalisations (each a field that cannot be the same on two runs):
 *  - `whmm://icon/<n>/`: the icon asset generation, a cache buster owned by the process;
 *  - the Unit Viewer session id (raw and URL encoded): made per session;
 *  - search `elapsedMs` (a timing).
 */
const normalise = (feature: Feature, text: string, sessionId: string) => {
  let out = text.replace(/whmm:\/\/icon\/\d+\//g, "whmm://icon/0/");
  if (sessionId) out = out.replaceAll(encodeURIComponent(sessionId), "SESSION").replaceAll(sessionId, "SESSION");
  if (feature === "search") out = out.replace(/"elapsedMs":[0-9.eE+-]+/g, '"elapsedMs":0');
  return out;
};

interface Difference {
  path: string;
  reference: unknown;
  actual: unknown;
}
/** The first difference in document order (nothing sorted; key order counts). */
const diffJson = (a: unknown, b: unknown, at: string): Difference | undefined => {
  if (Array.isArray(a) && Array.isArray(b)) {
    for (let i = 0; i < Math.min(a.length, b.length); i++) {
      const found = diffJson(a[i], b[i], `${at}[${i}]`);
      if (found) return found;
    }
    return a.length === b.length ? undefined : { path: `${at}.length`, reference: a.length, actual: b.length };
  }
  if (isObject(a) && isObject(b)) {
    const ka = Object.keys(a);
    const kb = Object.keys(b);
    for (let i = 0; i < Math.min(ka.length, kb.length); i++) {
      if (ka[i] !== kb[i]) return { path: `${at}.<key #${i}>`, reference: ka[i], actual: kb[i] };
      const found = diffJson(a[ka[i]], b[kb[i]], `${at}.${ka[i]}`);
      if (found) return found;
    }
    return ka.length === kb.length ? undefined : { path: `${at}.<key count>`, reference: ka.length, actual: kb.length };
  }
  return Object.is(a, b) ? undefined : { path: at, reference: a, actual: b };
};
const diffText = (reference: string, actual: string): Difference | undefined => {
  if (reference === actual) return undefined;
  try {
    return diffJson(JSON.parse(reference), JSON.parse(actual), "$") ?? { path: "$ (text)", reference, actual };
  } catch {
    let at = 0;
    while (at < reference.length && reference[at] === actual[at]) at++;
    return {
      path: `text offset ${at}`,
      reference: reference.slice(Math.max(0, at - 40), at + 80),
      actual: actual.slice(Math.max(0, at - 40), at + 80),
    };
  }
};

// -- the session --------------------------------------------------------------------------------------------------------

interface ProfileMod {
  [key: string]: unknown;
  path: string;
}
const makeMod = (modPath: string, loadOrder: number): ProfileMod => {
  const stat = fs.statSync(modPath);
  const name = path.basename(modPath);
  return {
    humanName: name.replace(/\.pack$/i, ""),
    name,
    path: modPath,
    imgPath: "",
    workshopId: "",
    isEnabled: true,
    modDirectory: path.dirname(modPath),
    isInData: path.dirname(modPath).toLowerCase().endsWith("\\data"),
    lastChanged: stat.mtimeMs,
    lastChangedLocal: stat.mtimeMs,
    loadOrder,
    author: "",
    isDeleted: false,
    isMovie: false,
    size: stat.size,
    isSymbolicLink: false,
    tags: [],
  };
};

interface Loaded {
  call: (channel: string, ...args: unknown[]) => Promise<any>;
  send: (channel: string, ...args: unknown[]) => void;
  trees: string[];
  appData: any;
  store: typeof import("../src/vanillaPackIndex/store");
}
const loadSession = async (userData: string, allVanillaPackNames: string[], mods: ProfileMod[]): Promise<Loaded> => {
  state.userData = userData;
  state.handlers.clear();
  state.listeners.clear();
  vi.resetModules();
  const { default: appData } = await import("../src/appData");
  const { registerIpcMainListeners } = await import("../src/ipcMainListeners");
  await (await import("../src/schema")).initializeAllSchemaForGame("wh3");
  const store = await import("../src/vanillaPackIndex/store");
  asWritable(appData).currentGame = "wh3";
  asWritable(appData).currentLanguage = "en" as never;
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: GAME_DIR,
    dataFolder: path.join(GAME_DIR, "data"),
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  } as never;
  asWritable(appData).allVanillaPackNames = new Set(allVanillaPackNames);
  asWritable(appData).enabledMods = mods as never;
  asWritable(appData).allMods = mods as never;
  // The captures and the index requests are Rust's: it holds the game, folders and pack names too.
  await syncRustAppState(userData);
  // Rust sends the trees itself: the JSON texts of `setSkillsData`, in order (tab mode, so every tree reaches this window).
  const trees: string[] = [];
  const webContents = {
    id: 1,
    send: (channel: string, payload: unknown) => {
      if (channel === "setSkillsData") trees.push(payload as string);
    },
    isDestroyed: () => false,
  };
  const quiet = (explicit: Record<string, unknown>) =>
    new Proxy(explicit, {
      get: (target, property) => (property in target ? target[property as string] : () => undefined),
    });
  asWritable(appData).skillTreesDisplayMode = "tab" as never;
  const mainWindow = quiet({ isDestroyed: () => false, webContents: quiet(webContents) });
  registerIpcMainListeners(mainWindow as never, false);
  const { windows } = await import("../src/mainWindows");
  // the window Rust's `setSkillsData` is forwarded to
  windows.mainWindow = mainWindow as never;
  const event = { sender: webContents, reply: () => undefined };
  return {
    appData,
    trees,
    store,
    call: async (channel, ...args) => {
      const handler = state.handlers.get(channel);
      if (!handler) throw new Error(`no handler for ${channel}`);
      return handler(event, ...args);
    },
    send: (channel, ...args) => {
      const listener = state.listeners.get(channel);
      if (!listener) throw new Error(`no listener for ${channel}`);
      void listener(event, ...args);
    },
  };
};

const waitFor = async (condition: () => boolean, label: string, timeoutMs = 900_000) => {
  const start = Date.now();
  while (!condition()) {
    if (Date.now() - start > timeoutMs) throw new Error(`timed out waiting for ${label}`);
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
};

/** Every `count`-th element, spread over the whole list, in list order. */
const spread = <T>(list: T[], count: number): T[] => {
  const step = Math.max(1, Math.floor(list.length / count));
  return list.filter((_, index) => index % step === 0).slice(0, count);
};
const byCodeUnit = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);

const SEARCHES: Array<{ label: string; query: string; regex: boolean; caseSensitive: boolean; kind: string }> = [
  { label: "db literal", query: "land_unit", regex: false, caseSensitive: false, kind: "db" },
  { label: "db regex", query: "wh3_main_\\w+_hu\\w*", regex: true, caseSensitive: true, kind: "db" },
  { label: "loc literal", query: "Karl Franz", regex: false, caseSensitive: true, kind: "loc" },
  { label: "loc regex", query: "Karl [Ff]ranz", regex: true, caseSensitive: true, kind: "loc" },
  { label: "text literal", query: "campaign_name", regex: false, caseSensitive: false, kind: "text" },
  { label: "text regex", query: "function\\s+\\w+_init", regex: true, caseSensitive: true, kind: "text" },
];
const TEXT_SEARCHES = SEARCHES.filter((search) => search.kind === "text").length;

/**
 * The first `wantData` candidates whose answer has data and the first `wantEmpty` that has none, in candidate order. The
 * answers are asked of the reference only (the plan is then replayed on the other side).
 */
const pickByData = async <T>(
  candidates: T[],
  hasData: (candidate: T) => Promise<boolean>,
  wantData: number,
  wantEmpty: number,
) => {
  const data: T[] = [];
  const empty: T[] = [];
  for (const candidate of candidates) {
    if (data.length >= wantData && empty.length >= wantEmpty) break;
    const found = await hasData(candidate);
    if (found && data.length < wantData) data.push(candidate);
    else if (!found && empty.length < wantEmpty) empty.push(candidate);
  }
  return { data, empty };
};

/** The calls of one session. In compare mode (and in a later session) the keys are the plan's; otherwise chosen here. */
const drive = async (loaded: Loaded, mods: ProfileMod[], plan: Plan, replay: boolean): Promise<Dump> => {
  const dump = Object.fromEntries(FEATURES.map((feature) => [feature, [] as Call[]])) as Dump;
  let sessionId = "";
  const ask = async (run: () => Promise<unknown>) => {
    try {
      return asText(await run());
    } catch (error) {
      return `__error__ ${error instanceof Error ? error.message : String(error)}`;
    }
  };
  const record = async (feature: Feature, id: string, run: () => Promise<unknown>) => {
    const text = await ask(run);
    dump[feature].push({ id, text: normalise(feature, text, sessionId) });
    return text;
  };
  const keys = async <T>(name: string, choose: () => Promise<T>): Promise<T> => {
    if (replay) return plan[name] as T;
    const value = await choose();
    plan[name] = value;
    return value;
  };
  const selected = async <T>(
    name: string,
    feature: Feature,
    candidates: T[],
    idOf: (candidate: T) => string,
    run: (candidate: T) => Promise<unknown>,
    wantData: number,
    wantEmpty: number,
  ) =>
    keys<T[]>(name, async () => {
      const { data, empty } = await pickByData(
        candidates,
        async (candidate) => emptyReason(feature, idOf(candidate), await ask(() => run(candidate))) === undefined,
        wantData,
        wantEmpty,
      );
      return [...data, ...empty];
    });

  // Skills
  loaded.appData.enabledMods = mods as never;
  const before = loaded.trees.length;
  loaded.send("requestSkillsData", mods);
  await waitFor(() => loaded.trees.length > before, "skills data");
  const defaultTree = loaded.trees[loaded.trees.length - 1];
  dump.skills.push({ id: "default tree", text: normalise("skills", defaultTree, "") });
  const firstTree = JSON.parse(defaultTree);
  const subtypes = await keys<Array<[string, number]>>("skills.trees", async () => {
    const all: Array<[string, number]> = [];
    for (const [subtype, sets] of Object.entries(firstTree.subtypesToSet as Record<string, string[]>))
      for (let index = 0; index < sets.length; index++) all.push([subtype, index]);
    return spread(
      all.toSorted((a, b) => byCodeUnit(`${a[0]}#${a[1]}`, `${b[0]}#${b[1]}`)),
      40,
    );
  });
  for (const [subtype, index] of subtypes)
    await record("skills", `tree ${subtype}#${index}`, () => loaded.call("prefetchSkillsForSubtype", subtype, index));
  await record("skills", "editor data", () => loaded.call("getSkillsEditorData"));

  // Technology: trees with nodes, and two that have none
  const sets = JSON.parse(await record("tech", "node sets", () => loaded.call("getTechnologyNodeSets"))) as Array<{
    key: string;
  }>;
  const treeKeys = await selected(
    "tech.trees",
    "tech",
    spread(
      sets.map((set) => set.key),
      60,
    ),
    (key) => `tree ${key}`,
    (key) => loaded.call("getTechnologyTree", key),
    16,
    2,
  );
  for (const key of treeKeys) await record("tech", `tree ${key}`, () => loaded.call("getTechnologyTree", key));
  await record("tech", "catalog", () => loaded.call("getTechnologyCatalog"));

  // Unit Viewer
  const unitCatalogText = asText(await loaded.call("getUnitViewerCatalog", mods));
  const unitCatalog = JSON.parse(unitCatalogText);
  sessionId = unitCatalog.sessionId ?? "";
  dump.unitViewer.push({ id: "catalog", text: normalise("unitViewer", unitCatalogText, sessionId) });
  const unitKeys = await keys<string[]>("unitViewer.units", async () =>
    spread(
      (unitCatalog.groups ?? []).flatMap((group: { units: Array<{ key: string }> }) =>
        group.units.map((unit) => unit.key),
      ),
      60,
    ),
  );
  for (const key of unitKeys)
    await record("unitViewer", `details ${key}`, () => loaded.call("getUnitViewerDetails", sessionId, key));
  await record("unitViewer", "parts", () => loaded.call("getVisualsUnitParts", mods));
  sessionId = "";

  // Ancillaries
  const ancillaryCatalog = JSON.parse(
    await record("ancillaries", "catalog", () => loaded.call("getAncillariesCatalog", mods)),
  );
  const ancillaryKeys = await keys<string[]>("ancillaries.details", async () =>
    spread(
      (ancillaryCatalog.catalog?.ancillaries ?? []).map((entry: { key: string }) => entry.key).toSorted(byCodeUnit),
      60,
    ),
  );
  for (const key of ancillaryKeys)
    await record("ancillaries", `detail ${key}`, () => loaded.call("getAncillariesDetail", mods, key));

  // Buildings: views and chains that have data (and a few that have none, listed as empty)
  const buildingsText = await record("buildings", "catalog", () => loaded.call("getBuildingsCatalog", mods));
  const catalog = JSON.parse(buildingsText).catalog ?? {};
  type View = { label: string; query: Record<string, unknown> };
  const factions = (catalog.factions ?? []).toSorted((a: any, b: any) => byCodeUnit(a.key, b.key));
  const campaigns: string[] = (catalog.campaigns ?? []).map((c: any) => c.key).toSorted(byCodeUnit);
  const pairs: Array<[string, string]> = [];
  for (const region of (catalog.regions ?? []).toSorted((a: any, b: any) => byCodeUnit(a.key, b.key)))
    for (const campaign of region.campaigns?.length ? region.campaigns : campaigns) pairs.push([campaign, region.key]);
  const normalViews: View[] = spread(pairs, 96).map(([campaign, region], i) => {
    const faction = factions[(i * 37) % Math.max(1, factions.length)];
    const query: Record<string, unknown> = { campaign, region };
    if (i % 2 === 1) query.mode = "normal";
    if (faction && i % 5 <= 2) query.culture = faction.culture;
    if (faction && (i % 5 === 1 || i % 5 === 2)) query.subculture = faction.subculture;
    if (faction && (i % 5 === 2 || i % 5 === 3)) query.faction = faction.key;
    return { label: `normal ${campaign}|${region}`, query };
  });
  const types: string[] = (catalog.foreignSlotTypes ?? []).map((t: any) => t.key).toSorted(byCodeUnit);
  const undercityViews: View[] = spread(types, 12).map((type) => ({
    label: `undercity ${type}`,
    query: { mode: "undercity", campaign: campaigns[0] ?? "", region: "", foreignSlotType: type },
  }));
  const hordeViews: View[] = spread(
    (catalog.cultures ?? []).map((c: any) => c.key).toSorted(byCodeUnit) as string[],
    10,
  ).map((culture) => ({
    label: `horde ${culture}`,
    query: { mode: "horde", campaign: campaigns[0] ?? "", region: "", culture },
  }));
  const viewRun = (view: View) => loaded.call("getBuildingsRegionView", mods, view.query);
  const viewId = (view: View) => `view ${view.label}`;
  const views = [
    ...(await selected("buildings.normal", "buildings", normalViews, viewId, viewRun, 24, 3)),
    ...(await selected("buildings.undercity", "buildings", undercityViews, viewId, viewRun, 8, 1)),
    ...(await selected("buildings.horde", "buildings", hordeViews, viewId, viewRun, 4, 2)),
  ];
  for (const view of views) await record("buildings", viewId(view), () => viewRun(view));
  const chains = [
    ...(await selected(
      "buildings.chains",
      "buildings",
      spread((catalog.chainKeys ?? []).toSorted(byCodeUnit) as string[], 160),
      (chain) => `cai ${chain}`,
      (chain) => loaded.call("getBuildingsCaiRows", mods, chain),
      40,
      3,
    )),
    "zz_no_such_chain",
  ];
  for (const chain of chains)
    await record("buildings", `cai ${chain}`, () => loaded.call("getBuildingsCaiRows", mods, chain));

  // Map
  await record("map", "wh3_main_combi", () => loaded.call("getEsfMap", mods, "wh3_main_combi"));

  // Search (db, loc and text; literal and regex)
  const sources = [{ kind: "vanilla" }, ...mods.map((mod) => ({ kind: "pack", path: mod.path }))];
  for (const search of SEARCHES) {
    const kinds = { db: false, loc: false, text: false, rigidModel: false, [search.kind]: true };
    await record("search", search.label, () =>
      loaded.call("runGlobalSearch", {
        searchId: `idxfix-${search.label}`,
        query: search.query,
        caseSensitive: search.caseSensitive,
        regex: search.regex,
        kinds,
        sources,
      }),
    );
  }
  return dump;
};

interface RowSummary {
  calls: number;
  withIndexPath: number;
  withIdentity: number;
  cacheOnly: number;
  degraded: number;
  degradedFalse: number;
  ready: number;
  /** The scalar result fields seen, with their values and counts (`ready`, `source`, ...). */
  fields: Record<string, number>;
}
const summarise = (commands: RecordedCommand[]) => {
  const out: Record<string, RowSummary> = {};
  for (const entry of commands) {
    const row = (out[entry.name] ??= {
      calls: 0,
      withIndexPath: 0,
      withIdentity: 0,
      cacheOnly: 0,
      degraded: 0,
      degradedFalse: 0,
      ready: 0,
      fields: {},
    });
    row.calls++;
    if (entry.hasIndexPath) row.withIndexPath++;
    if (entry.hasIdentity) row.withIdentity++;
    if (entry.cacheOnly) row.cacheOnly++;
    if (entry.fields.degraded === true) row.degraded++;
    if (entry.fields.degraded === false) row.degradedFalse++;
    if (entry.fields.ready === true) row.ready++;
    for (const [key, value] of Object.entries(entry.fields)) {
      const label = `${key}=${value}`;
      row.fields[label] = (row.fields[label] ?? 0) + 1;
    }
  }
  return out;
};

// -- the comparison (one function, used for the real comparison and for the detection test) -------------------------------

type Found = Difference & { feature: Feature; id: string };
const compareDumps = (reference: Dump, actual: Dump): Found[] => {
  const found: Found[] = [];
  for (const feature of FEATURES) {
    if (reference[feature].length !== actual[feature].length)
      found.push({
        feature,
        id: "(call count)",
        path: "calls",
        reference: reference[feature].length,
        actual: actual[feature].length,
      });
    reference[feature].forEach((ref, index) => {
      const call = actual[feature][index];
      if (!call) return;
      if (ref.id !== call.id) {
        found.push({ feature, id: ref.id, path: "id", reference: ref.id, actual: call.id });
        return;
      }
      const difference = diffText(ref.text, call.text);
      if (difference) found.push({ feature, id: call.id, ...difference });
    });
  }
  return found;
};

type Segment = string | number;
const pathText = (segments: Segment[]) =>
  segments.reduce<string>((at, s) => (typeof s === "number" ? `${at}[${s}]` : `${at}.${s}`), "$");
const LOOKS_LIKE_IDENTITY = /(^|\.)(key|id|sessionId|searchId|elapsedMs)$|Key$|Id$|Url$|Path$|Icon/;
const walk = (value: unknown, visit: (segments: Segment[], node: unknown) => void, segments: Segment[] = []) => {
  visit(segments, value);
  if (Array.isArray(value)) value.forEach((item, index) => walk(item, visit, [...segments, index]));
  else if (isObject(value)) for (const key of Object.keys(value)) walk(value[key], visit, [...segments, key]);
};
const getAt = (root: any, segments: Segment[]) => segments.reduce((node, segment) => node[segment], root);

type MutationKind = "string" | "number" | "array order" | "removed key";
interface Mutation {
  kind: MutationKind;
  id: string;
  path: string;
  reference: unknown;
  actual: unknown;
  text: string;
}
/**
 * One change deep in the data of a later answer that has data: never a key, an id, a session id, a path, an icon or
 * anything normalised. `reference` and `actual` are what the comparison must report (the changed copy is the reference).
 */
const mutationFor = (calls: Call[], feature: Feature, kind: MutationKind): Mutation | undefined => {
  const start = Math.floor(calls.length / 2);
  for (let index = start; index < calls.length; index++) {
    const call = calls[index];
    if (emptyReason(feature, call.id, call.text) !== undefined) continue;
    let parsed: any;
    try {
      parsed = JSON.parse(call.text);
    } catch {
      continue;
    }
    let target: { segments: Segment[]; at?: number } | undefined;
    walk(parsed, (segments, node) => {
      const last = String(segments[segments.length - 1] ?? "");
      if (segments.length < 3 || LOOKS_LIKE_IDENTITY.test(last)) return;
      if (
        kind === "string" &&
        typeof node === "string" &&
        node.length > 0 &&
        !node.includes("whmm://") &&
        !node.includes("SESSION")
      )
        target = { segments };
      else if (kind === "number" && typeof node === "number" && Number.isFinite(node)) target = { segments };
      else if (
        kind === "array order" &&
        Array.isArray(node) &&
        node.every((item) => typeof item === "string" || typeof item === "number")
      ) {
        const at = node.findIndex((item, i) => i + 1 < node.length && item !== node[i + 1]);
        if (at >= 0) target = { segments, at };
      } else if (kind === "removed key" && isObject(node) && Object.keys(node).length >= 2) target = { segments };
    });
    if (!target) continue;
    const copy = structuredClone(parsed);
    const holderPath = target.segments.slice(0, -1);
    const holder = getAt(copy, holderPath);
    const lastSegment = target.segments[target.segments.length - 1];
    const original = getAt(parsed, target.segments);
    if (kind === "string") {
      holder[lastSegment] = `${original}#CHANGED`;
      return {
        kind,
        id: call.id,
        path: pathText(target.segments),
        reference: `${original}#CHANGED`,
        actual: original,
        text: JSON.stringify(copy),
      };
    }
    if (kind === "number") {
      holder[lastSegment] = original + 1;
      return {
        kind,
        id: call.id,
        path: pathText(target.segments),
        reference: original + 1,
        actual: original,
        text: JSON.stringify(copy),
      };
    }
    if (kind === "array order") {
      const array = getAt(copy, target.segments) as unknown[];
      const at = target.at!;
      [array[at], array[at + 1]] = [array[at + 1], array[at]];
      return {
        kind,
        id: call.id,
        path: pathText([...target.segments, at]),
        reference: array[at],
        actual: (original as unknown[])[at],
        text: JSON.stringify(copy),
      };
    }
    const object = getAt(copy, target.segments) as Record<string, unknown>;
    const keys = Object.keys(object);
    delete object[keys[keys.length - 1]];
    return {
      kind,
      id: call.id,
      path: `${pathText(target.segments)}.<key count>`,
      reference: keys.length - 1,
      actual: keys.length,
      text: JSON.stringify(copy),
    };
  }
  return undefined;
};

const sha = (data: string | Buffer) => createHash("sha256").update(data).digest("hex");

/** Every input file with size and modified time; the same list must come out on both versions. */
const listInputs = (allVanillaPackNames: string[], mods: ProfileMod[]) => {
  const files: string[] = [
    ...allVanillaPackNames.map((name) => path.join(GAME_DIR, "data", name)),
    path.join(GAME_DIR, "data", "manifest.txt"),
    ...mods.map((mod) => mod.path),
  ];
  const campaigns = path.join(GAME_DIR, "data", "campaigns");
  if (fs.existsSync(campaigns))
    for (const entry of fs.readdirSync(campaigns, { withFileTypes: true }))
      if (entry.isDirectory()) {
        const startpos = path.join(campaigns, entry.name, "startpos.esf");
        if (fs.existsSync(startpos)) files.push(startpos);
      }
  return files.map((file) => {
    if (!fs.existsSync(file)) return { file, missing: true };
    const stat = fs.statSync(file);
    return { file, size: stat.size, mtimeMs: stat.mtimeMs };
  });
};

const waitForIndexFile = async (userData: string) => {
  const file = path.join(userData, "vanilla-pack-index-wh3.bin");
  let last = -1;
  let stable = 0;
  const start = Date.now();
  while (stable < 4) {
    if (Date.now() - start > 600_000) throw new Error("the vanilla pack index was not saved");
    await new Promise((resolve) => setTimeout(resolve, 500));
    const size = fs.existsSync(file) && !fs.existsSync(`${file}.building`) ? fs.statSync(file).size : -1;
    stable = size > 0 && size === last ? stable + 1 : 0;
    last = size;
  }
  const stat = fs.statSync(file);
  return { file, size: stat.size, mtimeMs: stat.mtimeMs };
};

describeFidelity(
  "vanilla index fix: features, map and search with a confirmed index",
  { timeout: 6 * 3600_000 },
  () => {
    it("gives the same answers", async () => {
      expect(OUT, "WHMM_IDXFIX_DIR").not.toBe("");
      if (MODE === "compare") expect(REF, "WHMM_IDXFIX_REF").not.toBe("");
      fs.mkdirSync(OUT, { recursive: true });
      const say = (line: string) => process.stderr.write(`${line}\n`);
      const log = vi.spyOn(console, "log").mockImplementation(() => undefined);
      const { allVanillaPackNames } = resolveCompatPackPaths(say);
      const mods =
        SET === "mods14"
          ? DEFAULT_MODS.filter((file) => fs.existsSync(file)).map((file, i) => makeMod(file, i + 1))
          : [];
      const inputs = listInputs(allVanillaPackNames, mods);
      const inputsText = JSON.stringify(inputs);
      fs.writeFileSync(path.join(OUT, "inputs.json"), inputsText);
      if (MODE === "compare") {
        const referenceInputs = fs.readFileSync(path.join(REF, "inputs.json"), "utf8");
        expect(sha(inputsText), "the two versions' inputs differ: nothing is compared").toBe(sha(referenceInputs));
      }

      const userData = path.join(os.tmpdir(), "idx2c", `ud-${MODE}-${SET}-${process.pid}`);
      fs.rmSync(userData, { recursive: true, force: true });
      fs.mkdirSync(userData, { recursive: true });

      // Session 1: make the index and wait until it is saved.
      const first = await loadSession(userData, allVanillaPackNames, mods);
      expect(await first.store.getVanillaPackIndex(), "no vanilla pack index").toBeDefined();
      const indexFile = await waitForIndexFile(userData);
      const addonPath = (await import("../src/native/loader")).getNativePath();
      const addonSha = addonPath ? sha(fs.readFileSync(addonPath)) : "";

      // Session 2: new modules, same userData: every model is built (nothing saved yet). Session 3: new modules again, so the
      // saved models are loaded from disk.
      const plan: Plan = MODE === "compare" ? gzRead(path.join(REF, "plan.json.gz")) : {};
      const sessions: Dump[] = [];
      const commandsOf: Array<ReturnType<typeof summarise>> = [];
      const elapsed: number[] = [];
      for (const session of [2, 3]) {
        state.commands.length = 0;
        const loaded = await loadSession(userData, allVanillaPackNames, mods);
        const started = Date.now();
        sessions.push(await drive(loaded, mods, plan, MODE === "compare" || session === 3));
        elapsed.push(Date.now() - started);
        commandsOf.push(summarise(state.commands));
      }
      log.mockRestore();
      const [dump, dump3] = sessions;

      for (const feature of FEATURES) {
        gzWrite(path.join(OUT, `${feature}.json.gz`), dump[feature]);
        gzWrite(path.join(OUT, `${feature}.s3.json.gz`), dump3[feature]);
      }
      gzWrite(path.join(OUT, "plan.json.gz"), plan);

      // What each answer holds: covered (has data) and empty (with the reason), per feature.
      const coverage = Object.fromEntries(
        FEATURES.map((feature) => {
          const calls = dump[feature];
          const empty = calls
            .map((call) => ({ id: call.id, reason: emptyReason(feature, call.id, call.text) }))
            .filter((entry) => entry.reason !== undefined);
          return [
            feature,
            {
              calls: calls.length,
              covered: calls.length - empty.length,
              bytes: calls.reduce((n, c) => n + c.text.length, 0),
              empty,
            },
          ];
        }),
      );
      const searchHits = dump.search.map((call, index) => {
        const value = JSON.parse(call.text);
        const kind = SEARCHES[index].kind;
        const own = (value.results ?? []).filter((hit: any) => hit.kind === kind);
        const bySource: Record<string, number> = {};
        for (const hit of own) {
          const source = path.basename(String(hit.packPath ?? ""));
          bySource[source] = (bySource[source] ?? 0) + 1;
        }
        return {
          id: call.id,
          kind,
          results: (value.results ?? []).length,
          ownKind: own.length,
          truncated: !!value.truncated,
          bySource,
        };
      });
      const report: Record<string, unknown> = {
        mode: MODE,
        set: SET,
        label: LABEL,
        addonPath,
        addonSha,
        indexFile,
        inputFiles: inputs.length,
        inputsSha: sha(inputsText),
        elapsedMs: elapsed,
        commandsSession2: commandsOf[0],
        commandsSession3: commandsOf[1],
        coverage,
        searchHits,
        differences: [] as unknown[],
        detection: {} as Record<string, unknown>,
      };

      fs.writeFileSync(path.join(OUT, "report.json"), JSON.stringify(report, null, 1));
      // Every search found something of its own kind (db hits also in a mod pack when mods are on).
      for (const hit of searchHits) expect(hit.ownKind, `${hit.id}: hits of its own kind`).toBeGreaterThan(0);
      for (const hit of searchHits.filter((entry) => entry.kind === "db")) {
        expect(hit.bySource["db.pack"] ?? 0, `${hit.id}: hits in the vanilla db.pack`).toBeGreaterThan(0);
        if (SET === "mods14")
          expect(
            Object.entries(hit.bySource)
              .filter(([source]) => source !== "db.pack")
              .reduce((n, [, count]) => n + count, 0),
            `${hit.id}: hits in a mod pack`,
          ).toBeGreaterThan(0);
      }
      // Enough answers with data per feature; only the planned empty ones (and `zz_no_such_chain`) may be empty.
      const MIN_COVERED: Record<Feature, number> = {
        skills: 40,
        tech: 14,
        unitViewer: 55,
        ancillaries: 55,
        buildings: 60,
        map: 1,
        search: 6,
      };
      const MAX_EMPTY: Record<Feature, number> = {
        skills: 0,
        tech: 2,
        unitViewer: 0,
        ancillaries: 0,
        buildings: 10,
        map: 0,
        search: 0,
      };
      for (const feature of FEATURES) {
        const row = (coverage as Record<string, { covered: number; empty: unknown[] }>)[feature];
        expect(row.covered, `${feature}: answers with data`).toBeGreaterThanOrEqual(MIN_COVERED[feature]);
        expect(row.empty.length, `${feature}: empty answers`).toBeLessThanOrEqual(MAX_EMPTY[feature]);
      }

      // Models loaded from disk in session 3: the cacheOnly lookup answers `ready: true` and nothing is built again.
      for (const name of ["unit_viewer_build", "ancillaries_build", "buildings_build"]) {
        const row = commandsOf[1][name];
        expect(row, `${name} in session 3`).toBeDefined();
        expect(row.calls, `${name}: calls in session 3`).toBe(1);
        expect(row.cacheOnly, `${name}: cacheOnly calls in session 3`).toBe(1);
        expect(row.ready, `${name}: model loaded from disk`).toBe(1);
        expect(row.withIndexPath, `${name}: a cacheOnly lookup carries no index`).toBe(0);
        expect(commandsOf[0][name].ready, `${name}: session 2 built`).toBe(1);
        expect(commandsOf[0][name].calls, `${name}: session 2 asked the disk first`).toBe(2);
      }
      // The index must have reached Rust in every other build, the map and the text searches, in both sessions.
      for (const [session, commands] of commandsOf.entries()) {
        for (const [name, row] of Object.entries(commands)) {
          if (!(name.endsWith("_build") || name === "esf_map" || name === "global_search")) continue;
          const expected = name === "global_search" ? TEXT_SEARCHES : row.calls - row.cacheOnly;
          expect(row.withIndexPath, `session ${session + 2}: ${name}: calls with an index path`).toBe(expected);
          if (MODE === "compare") {
            expect(row.withIdentity, `session ${session + 2}: ${name}: calls with an identity`).toBe(expected);
            expect(row.degraded, `session ${session + 2}: ${name}: degraded results`).toBe(0);
            if (name.endsWith("_build"))
              expect(
                row.degradedFalse,
                `session ${session + 2}: ${name}: results reporting degraded=false`,
              ).toBeGreaterThanOrEqual(expected);
          }
        }
      }

      // Within one version: what the saved models give equals what the builds gave.
      const withinVersion = compareDumps(dump, dump3);
      report.session3AgainstSession2 = withinVersion;

      if (MODE === "compare") {
        const load = (suffix: string): Dump =>
          Object.fromEntries(
            FEATURES.map((feature) => [feature, gzRead(path.join(REF, `${feature}${suffix}.json.gz`)) as Call[]]),
          ) as Dump;
        const reference = load("");
        const reference3 = load(".s3");
        const differences = compareDumps(reference, dump);
        const differences3 = compareDumps(reference3, dump3);
        report.differences = differences;
        report.differencesSession3 = differences3;
        // The comparison can fail: one change deep in a later answer with data, per feature and kind, in a copy of the
        // reference. The same function reports exactly that one difference, with both values.
        const detection = report.detection as Record<string, unknown>;
        for (const feature of FEATURES) {
          const kinds: Record<string, unknown> = {};
          for (const kind of ["string", "number", "array order", "removed key"] as MutationKind[]) {
            const mutation = mutationFor(reference[feature], feature, kind);
            if (!mutation) {
              kinds[kind] = "the data has none";
              continue;
            }
            const changed: Dump = {
              ...reference,
              [feature]: reference[feature].map((call) =>
                call.id === mutation.id ? { ...call, text: mutation.text } : call,
              ),
            };
            const found = compareDumps(changed, dump);
            const ok =
              found.length === 1 &&
              found[0].feature === feature &&
              found[0].id === mutation.id &&
              found[0].path === mutation.path &&
              Object.is(found[0].reference, mutation.reference) &&
              Object.is(found[0].actual, mutation.actual);
            kinds[kind] = {
              id: mutation.id,
              path: mutation.path,
              reference: mutation.reference,
              actual: mutation.actual,
              reported: found.slice(0, 2),
              ok,
            };
          }
          detection[feature] = kinds;
        }
      }
      fs.writeFileSync(path.join(OUT, "report.json"), JSON.stringify(report, null, 1));
      say(`${MODE} ${SET}: ${FEATURES.map((f) => `${f}=${dump[f].length}`).join(" ")} in ${elapsed.join("+")} ms`);

      expect(withinVersion.slice(0, 3), "session 3 (models from disk) differs from session 2").toEqual([]);
      if (MODE === "compare") {
        expect((report.differences as unknown[]).slice(0, 3), "differences between the versions (session 2)").toEqual(
          [],
        );
        expect(
          (report.differencesSession3 as unknown[]).slice(0, 3),
          "differences between the versions (session 3)",
        ).toEqual([]);
        for (const [feature, kinds] of Object.entries(report.detection as Record<string, Record<string, any>>)) {
          for (const [kind, result] of Object.entries(kinds))
            if (result !== "the data has none")
              expect(result.ok, `${feature}: detection of a changed ${kind}`).toBe(true);
          expect(
            Object.values(kinds).filter((result) => result !== "the data has none").length,
            `${feature}: kinds of change available`,
          ).toBeGreaterThan(0);
        }
      }
    });
  },
);
