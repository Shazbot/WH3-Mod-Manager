// What the Electron side still guarantees around the features whose inputs Rust owns, driven through the real handlers.
//
// The captures, the builds and the Skills/Technology handles are Rust's (`native/crates/whmm-backend/src/app/feature`,
// tested in `feature_tests.rs`, `uv_tests.rs` and `skills_tests.rs`). What is left here is the adapter contract: each
// member goes to its command with the mods in `sortByNameAndLoadOrder` order and answers in the shape the renderer
// expects; global search resolves the index only for vanilla file targets and keeps game A's request.
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { deserialize, serialize } from "node:v8";
import { afterEach, describe, expect, it, vi } from "vitest";
import { getNativeBinding } from "../../src/native/loader";
import { compress } from "../../src/native/zstd";
import { writeRawPack } from "../../src/packCore/packFile";
import { asWritable } from "../helpers/writableAppData";

const state = vi.hoisted(() => {
  type Listener = (...args: unknown[]) => unknown;
  const handlers = new Map<string, Listener>();
  const listeners = new Map<string, Listener>();
  const rendererListeners = new Map<string, Listener>();
  const sent = new Map<string, unknown[]>();
  const webContents = {
    isDestroyed: () => false,
    send: (channel: string, ...args: unknown[]) => {
      sent.set(channel, args);
      rendererListeners.get(channel)?.({}, ...deserialize(serialize(args)));
    },
  };
  const event = { sender: webContents, reply: () => undefined };
  const saveDialog = vi.fn();
  const openDialog = vi.fn();
  return {
    handlers,
    listeners,
    rendererListeners,
    sent,
    webContents,
    event,
    saveDialog,
    openDialog,
    userData: "",
    schemaPath: "",
  };
});

vi.mock("electron", () => {
  const stub = () =>
    new Proxy(function () {}, {
      get: (_target, property) => (property === "then" ? undefined : stub()),
      apply: () => undefined,
    });
  return {
    app: {
      getPath: () => state.userData,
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
    ipcRenderer: {
      invoke: async (channel: string, ...args: unknown[]) => {
        const handler = state.handlers.get(channel);
        if (!handler) throw new Error("Missing test IPC handler " + channel);
        return deserialize(serialize(await handler(state.event, ...args)));
      },
      send: (channel: string, ...args: unknown[]) => state.listeners.get(channel)?.(state.event, ...args),
      on: (channel: string, fn: (...args: unknown[]) => unknown) => state.rendererListeners.set(channel, fn),
    },
    webUtils: stub(),
    BrowserWindow: Object.assign(stub(), { getAllWindows: () => [], getFocusedWindow: () => null }),
    clipboard: stub(),
    dialog: { showSaveDialog: state.saveDialog, showOpenDialog: state.openDialog },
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

vi.mock("electron-is-dev", () => ({ default: false }));
vi.unmock("../../src/packsDataLoader");
vi.mock("electron-log/preload", () => ({}));
vi.mock("electron-log/main", () => {
  const log = {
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
  };
  return { default: log };
});
vi.mock("../../src/schema", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../src/schema")>();
  return { ...original, getSchemaFilePath: () => state.schemaPath };
});

const metadata = {
  game: "wh3" as const,
  byteMask: 3,
  refFileCount: 0,
  headerBuffer: Buffer.from([255, 255, 255, 127]),
  dependencies: [],
};

const stringField = (name: string) => ({
  name,
  field_type: "StringU16",
  is_reference: null,
  is_key: false,
  default_value: "",
  is_filename: false,
  description: "",
  ca_order: 0,
  is_bitwise: 0,
  enum_values: {},
});

const makeFixture = async () => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-feature-capture-ipc-"));
  state.userData = dir;
  await fs.writeFile(path.join(dir, "manifest.txt"), "");
  await fs.utimes(path.join(dir, "manifest.txt"), new Date(0), new Date(0));
  state.schemaPath = path.join(dir, "schema_wh3.json.zst");
  const definitions = {
    // The only table a Skills pack save without nodes writes.
    character_skill_node_sets_tables: [
      {
        version: 0,
        fields: [
          "key",
          "agent_subtype_key",
          "agent_key",
          "campaign_key",
          "faction_key",
          "subculture",
          "for_army",
          "for_navy",
        ].map(stringField),
      },
    ],
  };
  await fs.writeFile(state.schemaPath, Buffer.from(await compress(Buffer.from(JSON.stringify({ definitions })))));
  await writeRawPack(path.join(dir, "db.pack"), [], metadata);
  const { default: appData } = await import("../../src/appData");
  const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
  asWritable(appData).currentGame = "wh3";
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: dir,
    dataFolder: dir,
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  };
  const main = new Proxy(
    { webContents: state.webContents, isDestroyed: () => false },
    { get: (target, key) => Reflect.get(target, key) ?? (() => undefined) },
  );
  registerIpcMainListeners(main as never, false);
  await (await import("../../src/schema")).initializeSchemaForGame("wh3");
  return { dir };
};

const cleanup = async (dir: string) => {
  const { getMainBackend } = await import("../../src/backend/main");
  getMainBackend().releaseMemory?.();
  await fs.rm(dir, { recursive: true, force: true });
};

afterEach(async () => {
  vi.doUnmock("../../src/backend/native");
  vi.resetModules();
  for (const map of [state.handlers, state.listeners, state.rendererListeners, state.sent]) map.clear();
});

// --- The fake addon: Rust's side of the contract ---------------------------------------------------------------------

/** What the app state holds. The fake's capture reads it at the moment of the call, like Rust's one state read. */
interface World {
  game: string;
  dataFolder: string;
  language: string;
  english: boolean;
  packNames: string[];
  generation: number;
}

interface Fake {
  world: World;
  /** The calls the adapters make: `captureRequest`, `confirmed`, `resolve`, `db`, `loc`. */
  log: string[];
  searches: Array<Record<string, unknown>>;
  resolves: Array<Record<string, unknown>>;
  dbEnsures: string[];
  locEnsures: Array<{ game: string; packPaths: string[] }>;
  /** What `appConfirmedIndexNumber` answers. */
  confirmation: number | undefined;
  /** Runs right after the capture was taken (the same tick in which the app could switch games). */
  afterCapture?: () => void;
  /** Runs at the start of a cache ensure, so a test can switch the game while it is awaited. */
  atAwait?: (what: string) => void;
  memberAnswer?: (name: string, args: Record<string, unknown>) => unknown;
}

const requestOf = (world: World) => ({
  game: world.game,
  dataFolder: world.dataFolder,
  packNames: world.packNames,
  generation: world.generation,
  userDataPath: state.userData,
});

const identityOf = (request: { game: string; dataFolder: string }) => ({
  game: request.game,
  dataFolder: request.dataFolder,
  manifestSize: 1,
  manifestMtimeMs: 2,
  packCount: 2,
});

const installFake = (options: Partial<Pick<Fake, "confirmation">> = {}): Fake => {
  const fake: Fake = {
    world: {
      game: "wh3",
      dataFolder: "",
      language: "en",
      english: false,
      packNames: ["db.pack", "local_en.pack"],
      generation: 1,
    },
    log: [],
    searches: [],
    resolves: [],
    dbEnsures: [],
    locEnsures: [],
    confirmation: options.confirmation,
  };
  const command = async (name: string, argsJson: string) => {
    const args = JSON.parse(argsJson) as Record<string, any>;
    const memberAnswer = fake.memberAnswer?.(name, args);
    if (memberAnswer !== undefined) return JSON.stringify(memberAnswer);
    if (name === "app_vanilla_index_resolve") {
      fake.log.push("resolve");
      fake.resolves.push(args.request);
      fake.atAwait?.("resolve");
      await new Promise((resolve) => setImmediate(resolve));
      return JSON.stringify({
        arg: {
          identity: identityOf(args.request),
          path: fake.confirmation === undefined ? null : path.join(args.request.userDataPath, "index.bin"),
        },
        confirmation: fake.confirmation ?? null,
      });
    }
    if (name === "app_vanilla_db_cache_ensure") {
      fake.log.push("db");
      fake.dbEnsures.push(args.game);
      fake.atAwait?.("db");
      await new Promise((resolve) => setImmediate(resolve));
      return JSON.stringify({ path: path.join(state.userData, `db-${args.game}.bin`), result: { status: "opened" } });
    }
    if (name === "app_vanilla_loc_cache_ensure") {
      fake.log.push("loc");
      fake.locEnsures.push({ game: args.game, packPaths: args.packPaths });
      fake.atAwait?.("loc");
      await new Promise((resolve) => setImmediate(resolve));
      return JSON.stringify({ status: "opened", path: path.join(state.userData, "loc.bin") });
    }
    if (name === "global_search") {
      fake.searches.push(args);
      return JSON.stringify({
        success: true,
        searchId: "search",
        canceled: false,
        truncated: false,
        results: [],
        counts: { db: 0, loc: 0, text: 0, rigidModel: 0 },
        targetsSearched: 0,
        filesScanned: 0,
        skippedFiles: [],
        warnings: [],
      });
    }
    if (name === "default_table_versions") return "{}";
    if (name === "vanilla_cache_close") return "null";
    // The mirror and the optimizer talk to the backend on their own; none of it matters here.
    if (name.startsWith("app_") || name.startsWith("workshop_optimizer")) return "null";
    throw new Error(`Unexpected backend command ${name} with ${argsJson}`);
  };
  vi.doMock("../../src/backend/native", () => ({
    createNativeBackend: () => ({
      command,
      cancel: () => undefined,
      commandNames: () => [],
      appCaptureIndexRequest: () => {
        fake.log.push("captureRequest");
        const text = JSON.stringify(requestOf(fake.world));
        fake.afterCapture?.();
        return text;
      },
      appConfirmedIndexNumber: (requestJson?: string | null) => {
        fake.log.push(requestJson ? "confirmed:request" : "confirmed");
        return fake.confirmation ?? null;
      },
      appCacheGeneration: () => 0,
      appInvalidateCacheGeneration: () => undefined,
    }),
    logToConsole: () => undefined,
  }));
  return fake;
};

/** Everything of game B that must never reach an argument of a build or a search of game A. */
const GAME_B_MARKERS = /rome2|changed\.pack|other-data|other\.pack|local_fr|"fr"/;

/** The app moves on to game B (Rust state and the TS mirror both). */
const switchToB = (fake: Fake, dir: string, appData: typeof import("../../src/appData").default) => {
  fake.world = {
    game: "rome2",
    dataFolder: path.join(dir, "other-data"),
    language: "fr",
    english: true,
    packNames: ["other.pack", "local_fr.pack"],
    generation: fake.world.generation + 1,
  };
  asWritable(appData).currentGame = "rome2";
  appData.gamesToGameFolderPaths.rome2 = {
    ...appData.gamesToGameFolderPaths.wh3,
    dataFolder: path.join(dir, "other-data"),
  };
  for (const mod of appData.enabledMods) mod.path = path.join(dir, "changed.pack");
};

const modOf = (dir: string, name: string, loadOrder: number) =>
  ({ name, path: path.join(dir, name), loadOrder, isEnabled: true, lastChangedLocal: loadOrder }) as Mod;

const withScenario = async <T>(
  options: Partial<Pick<Fake, "confirmation">>,
  body: (fake: Fake, dir: string, appData: typeof import("../../src/appData").default) => Promise<T>,
): Promise<T> => {
  vi.resetModules();
  const fake = installFake(options);
  const fx = await makeFixture();
  fake.world.dataFolder = fx.dir;
  try {
    const { default: appData } = await import("../../src/appData");
    return await body(fake, fx.dir, appData);
  } finally {
    await cleanup(fx.dir);
    vi.doUnmock("../../src/backend/native");
    vi.resetModules();
    for (const map of [state.handlers, state.listeners, state.rendererListeners, state.sent]) map.clear();
  }
};

describe.skipIf(!getNativeBinding())("Skills and Technology through Electron IPC", () => {
  /** Records the member commands and answers them with `answers` (`null` for the rest). */
  const members = (fake: Fake, answers: Record<string, unknown> = {}) => {
    const calls: Array<[string, Record<string, any>]> = [];
    fake.memberAnswer = (name, args) => {
      if (!/^app_(skills|tech|save)_/.test(name)) return undefined;
      calls.push([name, args]);
      const answer = answers[name];
      if (answer instanceof Error) throw answer;
      return answer === undefined ? null : answer;
    };
    return calls;
  };
  const names = (mods: Array<{ name: string }>) => mods.map((mod) => mod.name);

  it("passes each Skills member to its command with the mods sorted", async () => {
    await withScenario({}, async (fake, dir, appData) => {
      const calls = members(fake, { app_skills_prefetch: { tree: 1 } });
      const mods = [modOf(dir, "b.pack", 2), modOf(dir, "a.pack", 1)];
      asWritable(appData).enabledMods = mods;
      state.listeners.get("requestSkillsData")!(state.event, mods);
      state.listeners.get("getSkillsForSubtype")!(state.event, "sub", 1, "request");
      state.listeners.get("setSkillsSelection")!(state.event, "sub", 2);
      state.listeners.get("createNewSkillTree")!(state.event, "new");
      state.listeners.get("skillsAreReady")!(state.event);
      await expect(state.handlers.get("prefetchSkillsForSubtype")!(state.event, "sub", 3)).resolves.toBe('{"tree":1}');
      await expect(state.handlers.get("getSkillsEditorData")!(state.event)).resolves.toBeUndefined();
      expect(calls.map(([name]) => name)).toEqual([
        "app_skills_request_data",
        "app_skills_for_subtype",
        "app_skills_set_selection",
        "app_skills_create_tree",
        "app_skills_window",
        "app_skills_prefetch",
        "app_skills_editor_data",
      ]);
      const args = Object.fromEntries(calls);
      expect(names(args.app_skills_request_data.mods)).toEqual(["a.pack", "b.pack"]);
      expect(args.app_skills_for_subtype).toMatchObject({ subtype: "sub", subtypeIndex: 1, requestId: "request" });
      expect(names(args.app_skills_for_subtype.enabledMods)).toEqual(["a.pack", "b.pack"]);
      expect(args.app_skills_set_selection).toEqual({ subtype: "sub", subtypeIndex: 2 });
      expect(args.app_skills_create_tree.subtype).toBe("new");
      expect(args.app_skills_window).toEqual({ event: "ready" });
    });
  });

  it("answers the Technology members and the saves in the renderer's shapes", async () => {
    await withScenario({}, async (fake, dir, appData) => {
      const calls = members(fake, {
        app_tech_node_sets: [],
        app_tech_model_key: "signature:1",
        app_save_technology_pack: { success: true, packName: "out.pack" },
        app_save_skills_pack: new Error("broken"),
      });
      asWritable(appData).enabledMods = [modOf(dir, "b.pack", 2), modOf(dir, "a.pack", 1)];
      await expect(state.handlers.get("getTechnologyNodeSets")!(state.event)).resolves.toBe("[]");
      // the backend's text goes through as it is
      await expect(state.handlers.get("getTechnologyTree")!(state.event, "set")).resolves.toBe("null");
      await expect(state.handlers.get("getTechnologyModelKey")!(state.event)).resolves.toBe("signature:1");
      await expect(state.handlers.get("getTechnologyCatalog")!(state.event)).resolves.toBe("null");
      await expect(state.handlers.get("saveTechnologyPack")!(state.event, { packName: "x" })).resolves.toEqual({
        success: true,
        packName: "out.pack",
      });
      await expect(state.handlers.get("saveSkillsPack")!(state.event, { packName: "x" })).resolves.toMatchObject({
        success: false,
        error: expect.stringContaining("broken"),
      });
      const args = Object.fromEntries(calls);
      expect(names(args.app_tech_tree.mods)).toEqual(["a.pack", "b.pack"]);
      expect(args.app_save_technology_pack.dataJson).toBe('{"packName":"x"}');
      expect(args.app_save_skills_pack).toMatchObject({ dataJson: '{"packName":"x"}', nowMs: expect.any(Number) });
    });
  });
});

describe.skipIf(!getNativeBinding())("global search keeps game A's inputs through Electron IPC", () => {
  const searchRequest = (kinds: { db: boolean; loc: boolean; text: boolean }) => ({
    searchId: "search",
    query: "needle",
    caseSensitive: false,
    regex: false,
    kinds: { ...kinds, rigidModel: false },
    sources: [{ kind: "vanilla" }],
  });

  it.each(["db", "loc", "resolve"])(
    "switching the game at the %s await changes none of the arguments global_search gets",
    { timeout: 120_000 },
    async (at) => {
      const run = (hookAt?: string) =>
        withScenario({ confirmation: 1 }, async (fake, dir, appData) => {
          asWritable(appData).allMods = [modOf(dir, "original.pack", 1)];
          asWritable(appData).enabledMods = appData.allMods;
          let switched = false;
          fake.atAwait = (what) => {
            if (what === hookAt && !switched) {
              switched = true;
              switchToB(fake, dir, appData);
            }
          };
          await state.handlers.get("runGlobalSearch")!(state.event, searchRequest({ db: true, loc: true, text: true }));
          return { fake, switched, dir };
        });
      const control = await run();
      expect(control.fake.searches).toHaveLength(1);
      expect(control.fake.searches[0]).toMatchObject({ game: "wh3" });
      expect(control.fake.searches[0].vanillaDbCachePath).toBeTruthy();
      expect(control.fake.searches[0].vanillaLocCachePath).toBeTruthy();
      expect(control.fake.searches[0].vanillaPackIndex).toMatchObject({ identity: { game: "wh3" } });
      const switched = await run(at);
      expect(switched.switched).toBe(true);
      expect(switched.fake.searches).toHaveLength(1);
      expect(JSON.stringify(switched.fake.searches)).not.toMatch(GAME_B_MARKERS);
      // The index request is the one captured for game A, whatever the game became while the caches were awaited.
      expect(switched.fake.resolves).toHaveLength(1);
      expect(switched.fake.resolves[0]).toMatchObject({ game: "wh3", generation: 1 });
      expect(switched.fake.locEnsures[0].game).toBe("wh3");
      // The DB cache path goes where the current game is still game A, as before the move to Rust.
      const search = switched.fake.searches[0];
      expect("vanillaDbCachePath" in search).toBe(at !== "db");
      const norm = (value: unknown, dir: string) =>
        JSON.parse(JSON.stringify(value).replaceAll(JSON.stringify(dir).slice(1, -1), "<DIR>"));
      const strip = (value: Record<string, unknown>) => {
        const copy = { ...value };
        delete copy.vanillaDbCachePath;
        return copy;
      };
      expect(norm(strip(search), switched.dir)).toEqual(norm(strip(control.fake.searches[0]), control.dir));
    },
  );

  it("asks for the index only when a vanilla file search needs it", { timeout: 120_000 }, async () => {
    await withScenario({ confirmation: 1 }, async (fake, dir, appData) => {
      asWritable(appData).allMods = [modOf(dir, "original.pack", 1)];
      await state.handlers.get("runGlobalSearch")!(state.event, searchRequest({ db: true, loc: true, text: false }));
      expect(fake.searches[0].vanillaPackIndex).toBeNull();
      expect(fake.log.filter((entry) => entry === "resolve" || entry.startsWith("confirmed"))).toEqual([]);
      await state.handlers.get("runGlobalSearch")!(state.event, searchRequest({ db: false, loc: false, text: true }));
      expect(fake.searches[1].vanillaPackIndex).toMatchObject({ identity: { game: "wh3" } });
      expect(fake.log.filter((entry) => entry === "resolve")).toHaveLength(1);
    });
  });
});

describe.skipIf(!getNativeBinding())("T3d feature replies through Electron IPC", () => {
  it("uses one command for the map and Buildings members and preserves their IPC reply forms", async () => {
    await withScenario({}, async (fake, dir) => {
      const expected = { success: true, model: { key: "one" } };
      const answer = vi.fn((name: string) =>
        name === "app_get_esf_map" ? { success: false, error: "map missing" } : expected,
      );
      fake.memberAnswer = answer;
      const mods = [modOf(dir, "b.pack", 2), modOf(dir, "a.pack", 1)];
      const sentMods = mods.toReversed().map(({ path, name, humanName, loadOrder, lastChangedLocal }) => ({
        path,
        name,
        humanName,
        loadOrder,
        lastChangedLocal,
      }));
      const query = { campaign: "wh3_main_combi", region: "one" };
      await expect(state.handlers.get("getBuildingsCatalog")!(state.event, mods)).resolves.toBe(
        JSON.stringify(expected),
      );
      await expect(state.handlers.get("getBuildingsRegionView")!(state.event, mods, query)).resolves.toEqual(expected);
      await expect(state.handlers.get("getBuildingsCaiRows")!(state.event, mods, "chain")).resolves.toEqual(expected);
      await expect(state.handlers.get("getEsfMap")!(state.event, mods, "wh3_main_combi")).resolves.toEqual({
        success: false,
        error: "map missing",
      });
      expect(answer.mock.calls).toEqual([
        ["app_get_buildings_catalog", { mods: sentMods }],
        ["app_get_buildings_region_view", { mods: sentMods, query }],
        ["app_get_buildings_cai_rows", { mods: sentMods, chainKey: "chain" }],
        ["app_get_esf_map", { mods: sentMods, campaign: "wh3_main_combi" }],
      ]);
    });
  });

  it("keeps the path picker in Electron and delegates the campaign file operations", async () => {
    await withScenario({}, async (fake) => {
      const answer = vi.fn((name: string) => {
        if (name === "app_map_dialog_game_path") return "game";
        if (name === "app_prepare_campaign_save_export") return { success: true, defaultPath: "copy.save" };
        return { success: true };
      });
      fake.memberAnswer = answer;
      state.saveDialog.mockReset().mockResolvedValue({ canceled: false, filePath: "selected" });
      state.openDialog.mockReset().mockResolvedValue({ canceled: false, filePaths: ["picked.save"] });
      await expect(state.handlers.get("exportRegionOwnership")!(state.event, "{}", "")).resolves.toEqual({
        success: true,
      });
      expect(state.saveDialog).toHaveBeenCalledWith(
        expect.anything(),
        expect.objectContaining({ defaultPath: path.join("game", "map.json") }),
      );
      await expect(state.handlers.get("importRegionOwnership")!(state.event)).resolves.toEqual({ success: true });
      await expect(state.handlers.get("importRegionOwnership")!(state.event, "named.save")).resolves.toEqual({
        success: true,
      });
      await expect(
        state.handlers.get("exportCampaignSave")!(state.event, "source.save", { actions: [] }),
      ).resolves.toEqual({ success: true });
      expect(answer.mock.calls).toEqual([
        ["app_map_dialog_game_path", {}],
        ["app_write_region_ownership", { path: "selected", json: "{}" }],
        ["app_map_dialog_game_path", {}],
        ["app_read_region_ownership_file", { path: "picked.save" }],
        ["app_read_region_ownership_save", { name: "named.save" }],
        ["app_prepare_campaign_save_export", { sourcePath: "source.save" }],
        ["app_write_campaign_save", { sourcePath: "source.save", outputPath: "selected", editsJson: '{"actions":[]}' }],
      ]);
    });
  });
});
