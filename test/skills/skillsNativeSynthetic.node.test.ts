// The skills data on a small synthetic world (S3b-1): hand-made packs for the overlay rules (see
// test/helpers/skillsWorld.ts), read through the real IPC handlers (`requestSkillsData`, `prefetchSkillsForSubtype`,
// `getSkillsEditorData`, `createNewSkillTree`), whose build is the Rust `skills_*` commands. Not gated; needs the
// addon. The expected answers are frozen in test/fixtures/skillsSyntheticGolden.json: they come from Rust after being
// compared with the retired TypeScript build on the same packs (the differences are listed in docs/NATIVE.md S3b-1).
// With WHMM_SYNTH_DUMP=<dir> the test writes the answers it got instead of comparing them (that is how the TypeScript
// build was dumped).
import { freezeRustWorld } from "../helpers/rustGoldenInputs";
import { toSortedModArgs } from "../../src/featureModArgs";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import { buildSkillsWorld } from "../helpers/skillsWorld";
import { DBNameToDBVersions, initializeAllSchemaForGame } from "../../src/schema";
import { getNativeBinding, resetNativeBindingForTests } from "../../src/native/loader";
import { asWritable } from "../helpers/writableAppData";
import { syncRustAppState } from "../helpers/rustAppState";
import { readSavedPack } from "../helpers/savedPack";
import { skillsSaveCases } from "../helpers/skillsSaveCases";

const state = vi.hoisted(() => ({
  userData: "",
  handlers: new Map<string, (...args: unknown[]) => unknown>(),
  listeners: new Map<string, (...args: unknown[]) => unknown>(),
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

// test/setup/node.ts stubs this module for every test; the builders need the real one.
vi.unmock("../../src/packsDataLoader");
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

const env = process.env;
const ROOT = path.join(os.tmpdir(), `whmm-skills-synthetic-${process.pid}`);
const GOLDEN_PATH = path.resolve(__dirname, "../fixtures/skillsSyntheticGolden.json");
const SAVES_GOLDEN_PATH = path.resolve(__dirname, "../fixtures/skillsSavesGolden.json");
const available = !!getNativeBinding() || env.WHMM_SYNTH_DUMP !== undefined;

interface Mod {
  [key: string]: unknown;
  path: string;
}
interface Loaded {
  call: (channel: string, ...args: unknown[]) => Promise<any>;
  send: (channel: string, ...args: unknown[]) => void;
  appData: any;
  trees: string[];
}

const loadFresh = async (userData: string, dataFolder: string): Promise<Loaded> => {
  state.userData = userData;
  state.handlers.clear();
  state.listeners.clear();
  vi.resetModules();
  const { default: appData } = await import("../../src/appData");
  const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
  await (await import("../../src/schema")).initializeAllSchemaForGame("wh3");
  asWritable(appData).currentGame = "wh3";
  asWritable(appData).currentLanguage = "en" as never;
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: path.dirname(dataFolder),
    dataFolder,
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  } as never;
  asWritable(appData).allVanillaPackNames = new Set(["db.pack", "local_en.pack"]);
  // Rust sends the trees itself: the JSON texts of `setSkillsData`, in order (tab mode, so every tree reaches this window).
  const trees: string[] = [];
  const webContents = {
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
  await syncRustAppState(userData);
  const mainWindow = quiet({ isDestroyed: () => false, webContents: quiet(webContents) });
  registerIpcMainListeners(mainWindow as never, false);
  const { windows } = await import("../../src/mainWindows");
  // the window Rust's `setSkillsData` is forwarded to
  windows.mainWindow = mainWindow as never;
  const event = { sender: webContents, reply: () => undefined };
  return {
    appData,
    trees,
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

const waitFor = async (condition: () => boolean, label: string) => {
  const start = Date.now();
  while (!condition()) {
    if (Date.now() - start > 120_000) throw new Error(`timed out waiting for ${label}`);
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
};

/** `requestSkillsData`, until its tree arrived. */
const requestTrees = async (loaded: Loaded, mods: Mod[]) => {
  const before = loaded.trees.length;
  loaded.send("requestSkillsData", mods);
  await waitFor(() => loaded.trees.length > before, "skills data");
};

const toMod = (entry: { path: string; humanName: string; name: string; loadOrder: number }): Mod => {
  const stat = fs.statSync(entry.path);
  return {
    humanName: entry.humanName,
    name: entry.name,
    path: entry.path,
    imgPath: "",
    workshopId: "",
    isEnabled: true,
    modDirectory: path.dirname(entry.path),
    isInData: false,
    lastChanged: stat.mtimeMs,
    lastChangedLocal: stat.mtimeMs,
    loadOrder: entry.loadOrder,
    author: "",
    isDeleted: false,
    isMovie: false,
    size: stat.size,
    isSymbolicLink: false,
    tags: [],
  };
};

/** A snapshot: the TypeScript build answered live objects that later calls (a staged set) change. */
const asObject = (answer: unknown) =>
  typeof answer === "string" ? JSON.parse(answer) : JSON.parse(JSON.stringify(answer));
/** Icon asset generations and the staged set's timestamp are not part of the answer. */
const normalise = (value: unknown) =>
  JSON.parse(
    JSON.stringify(value)
      .replace(/whmm:\/\/icon\/\d+\//g, "whmm://icon/0/")
      .replace(/new_skill_set_st1_\d+/g, "new_skill_set_st1_T"),
  );

const makeWorld = async (extraDbFiles?: () => Array<{ name: string; buffer: Buffer }>) => {
  fs.rmSync(ROOT, { recursive: true, force: true });
  await initializeAllSchemaForGame("wh3");
  return buildSkillsWorld(
    ROOT,
    (name) => {
      const versions = DBNameToDBVersions.wh3[name];
      if (!versions?.length) throw new Error(`no schema for ${name}`);
      return versions[0];
    },
    extraDbFiles?.(),
  );
};

/** An empty table with an older version in `db.pack`: saves must write that version, not the newest one. */
const olderVersionTable = () => {
  const header = Buffer.from([0xfc, 0xfd, 0xfe, 0xff, 5, 0, 0, 0, 1, 0, 0, 0, 0]);
  return [{ name: "db\\character_skill_nodes_tables\\zz_old", buffer: header }];
};

/** Every tree (subtype x set), the editor data and a staged new set, in one user data folder. */
const answers = async (loaded: Loaded, mods: Mod[]) => {
  loaded.appData.enabledMods = mods;
  await requestTrees(loaded, mods);
  const first = asObject(await loaded.call("prefetchSkillsForSubtype", "wh_main_emp_karl_franz", 0));
  const trees: Record<string, unknown> = {};
  for (const [subtype, sets] of Object.entries(first.subtypesToSet as Record<string, string[]>)) {
    for (let index = 0; index < sets.length; index++) {
      trees[`${subtype}#${index}`] = asObject(await loaded.call("prefetchSkillsForSubtype", subtype, index));
    }
  }
  const editor = asObject(await loaded.call("getSkillsEditorData"));
  // a staged set is an empty tree on the subtype's next index
  const stagedIndex = (first.subtypesToSet.st1 as string[]).length;
  loaded.send("createNewSkillTree", "st1");
  await waitFor(() => {
    const sent = loaded.trees.length > 0 ? asObject(loaded.trees[loaded.trees.length - 1]) : undefined;
    return sent?.currentSubtype === "st1" && sent?.currentSubtypeIndex === stagedIndex;
  }, "staged tree");
  const staged = asObject(await loaded.call("prefetchSkillsForSubtype", "st1", stagedIndex));
  return normalise({ trees, editor, staged });
};

describe.skipIf(!available)("skills data on a synthetic world", () => {
  afterEach(() => {
    delete env.WHMM_NATIVE;
    resetNativeBindingForTests();
  });

  it("writes both Skills save variants and reports destination failures", async () => {
    const world = await makeWorld();
    const userData = path.join(ROOT, "userdata-save");
    fs.mkdirSync(userData, { recursive: true });
    const loaded = await loadFresh(userData, world.dataFolder);
    loaded.appData.enabledMods = [];
    await requestTrees(loaded, []);

    try {
      const common = { subtype: "st1", subtypeIndex: 0, edges: [], generationTimestamp: "123" };
      const cases = [
        ["saveSkillsPack", { ...common, nodes: [] }],
        [
          "saveSkillsChanges",
          {
            ...common,
            overrideNodes: [{ originalNodeKey: "node", characterSkillKey: "skill", tier: 0, indent: 0 }],
            newNodes: [],
            replacedNodes: [],
            deletedNodeKeys: [],
          },
        ],
      ] as const;
      for (const [channel, data] of cases) {
        const packName = channel + ".pack";
        const packPath = path.join(ROOT, packName);
        await expect(
          loaded.call(channel, { ...data, packName, packDirectory: path.join(ROOT, "missing") }),
        ).resolves.toEqual({ success: false, error: expect.stringMatching(/Pack save failed/) });
        expect(fs.existsSync(path.join(ROOT, "missing"))).toBe(false);
        await expect(loaded.call(channel, { ...data, packName, packDirectory: ROOT })).resolves.toEqual({
          success: true,
          packName,
          packPath,
        });
        expect(fs.readFileSync(packPath).subarray(0, 4).toString()).toBe("PFH5");
      }
    } finally {
      fs.rmSync(ROOT, { recursive: true, force: true });
    }
  }, 120_000);

  it("writes the frozen save packs", async () => {
    const world = await makeWorld(olderVersionTable);
    const [a, b, c] = world.mods.map(toMod);
    const userData = path.join(ROOT, "userdata-saves-golden");
    const out = path.join(ROOT, "out");
    fs.mkdirSync(userData, { recursive: true });
    fs.mkdirSync(out, { recursive: true });
    const loaded = await loadFresh(userData, world.dataFolder);
    loaded.appData.enabledMods = [a, b, c];
    await requestTrees(loaded, loaded.appData.enabledMods);
    const { getMainBackend } = await import("../../src/backend/main");
    const clock = vi.spyOn(Date, "now").mockReturnValue(1700000000000);
    const portable = (value: unknown) =>
      JSON.parse(JSON.stringify(value).split(JSON.stringify(ROOT).slice(1, -1)).join("<root>").replace(/\\\\/g, "/"));

    const results: Record<string, unknown> = {};
    freezeRustWorld("skillsSaves", ROOT, ["game", "mods"], {
      mods: toSortedModArgs([a, b, c]),
      cases: skillsSaveCases,
    });
    try {
      for (const { name, channel, data, prefix, model } of skillsSaveCases) {
        asWritable(loaded.appData).moddersPrefix = prefix ?? "";
        await syncRustAppState(userData);
        // "stale": the backend lost the handle's model. "none": the shell has no handle (a model call dropped it).
        if (model) getMainBackend().releaseMemory?.();
        if (model === "none") await loaded.call("getSkillsEditorData");
        const answer = await loaded.call(channel, { packName: name, packDirectory: out, ...data });
        results[name] = portable({
          answer,
          handleDropped: model === "stale" ? (await loaded.call("getSkillsEditorData")) === undefined : undefined,
          pack: answer.success ? readSavedPack(answer.packPath) : undefined,
        });
        if (model) await requestTrees(loaded, loaded.appData.enabledMods);
      }
      // no data folder: the first thing a save answers
      loaded.appData.gamesToGameFolderPaths.wh3 = { ...loaded.appData.gamesToGameFolderPaths.wh3, dataFolder: "" };
      await syncRustAppState(userData);
      for (const channel of ["saveSkillsPack", "saveSkillsChanges"]) {
        results[`${channel}_no_data_folder`] = await loaded.call(channel, { packName: "x" });
      }
    } finally {
      clock.mockRestore();
      fs.rmSync(ROOT, { recursive: true, force: true });
    }
    if (env.WHMM_UPDATE_GOLDEN === "1") {
      fs.writeFileSync(SAVES_GOLDEN_PATH, `${JSON.stringify(results, null, 1)}\n`);
      return;
    }
    const golden = JSON.parse(fs.readFileSync(SAVES_GOLDEN_PATH, "utf8")) as Record<string, unknown>;
    expect(Object.keys(results)).toEqual(Object.keys(golden));
    for (const [name, result] of Object.entries(results)) expect(result, name).toEqual(golden[name]);
  }, 300_000);

  it("builds the frozen answers", async () => {
    const world = await makeWorld();
    const [a, b, c] = world.mods.map(toMod);
    const scenarios: Record<string, Mod[]> = {
      vanilla: [],
      all: [a, b, c],
      reversedInput: [c, b, a],
      aOnly: [a],
      bOnly: [b],
      plainOnly: [c],
    };
    freezeRustWorld("skills", ROOT, ["game", "mods"], {
      scenarios: Object.fromEntries(Object.entries(scenarios).map(([name, mods]) => [name, toSortedModArgs(mods)])),
    });
    const results: Record<string, unknown> = {};
    for (const [name, mods] of Object.entries(scenarios)) {
      const userData = path.join(ROOT, `userdata-${name}`);
      fs.mkdirSync(userData, { recursive: true });
      results[name] = await answers(await loadFresh(userData, world.dataFolder), mods);
    }
    fs.rmSync(ROOT, { recursive: true, force: true });
    if (env.WHMM_SYNTH_DUMP) {
      fs.mkdirSync(env.WHMM_SYNTH_DUMP, { recursive: true });
      fs.writeFileSync(path.join(env.WHMM_SYNTH_DUMP, "skills-synthetic.json"), JSON.stringify(results));
      return;
    }
    if (env.WHMM_UPDATE_GOLDEN === "1") {
      fs.writeFileSync(GOLDEN_PATH, `${JSON.stringify(results, null, 1)}\n`);
      return;
    }
    const golden = JSON.parse(fs.readFileSync(GOLDEN_PATH, "utf8")) as Record<string, unknown>;
    expect(Object.keys(golden).sort()).toEqual(Object.keys(results).sort());
    for (const [name, result] of Object.entries(results)) {
      expect(result, name).toEqual(golden[name]);
      expect(JSON.stringify(result) === JSON.stringify(golden[name]), `${name}: same key and array order`).toBe(true);
    }
  }, 300_000);

  it.skipIf(!!env.WHMM_SYNTH_DUMP)(
    "answers with the native backend error when the addon is off (WHMM_NATIVE=off)",
    async () => {
      const world = await makeWorld();
      const userData = path.join(ROOT, "userdata-off");
      fs.mkdirSync(userData, { recursive: true });
      env.WHMM_NATIVE = "off";
      resetNativeBindingForTests();
      const loaded = await loadFresh(userData, world.dataFolder);
      // a build fails with the clear addon error (the event handler logs it) and sends nothing
      loaded.appData.enabledMods = [toMod(world.mods[0])];
      loaded.send("requestSkillsData", loaded.appData.enabledMods);
      await new Promise((resolve) => setTimeout(resolve, 500));
      expect(loaded.trees).toEqual([]);
      // a query rejects with it
      await expect(loaded.call("getSkillsEditorData")).rejects.toThrow(
        /The Rust backend needs the WHMM native addon.*WHMM_NATIVE=off/,
      );
      fs.rmSync(ROOT, { recursive: true, force: true });
    },
    120_000,
  );
});
