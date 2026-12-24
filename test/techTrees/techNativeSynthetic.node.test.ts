// The technology data on a small synthetic world (S3b-2): hand-made packs (test/helpers/techWorld.ts) read through the
// real IPC handlers (`getTechnologyNodeSets`, `getTechnologyTree`, `getTechnologyCatalog`) and the two save handlers
// (`saveTechnologyChanges`, `saveTechnologyPack`), whose reads are the Rust `tech_*` commands. Not gated; needs the
// addon. The expected answers are frozen in test/fixtures/techSyntheticGolden.json: they come from Rust after being
// compared with the retired TypeScript build on the same packs (the differences are listed in docs/NATIVE.md S3b-2).
// The written packs are hashed per file: the save results were identical to the TypeScript build's.
// With WHMM_SYNTH_DUMP=<dir> the test writes the answers it got instead of comparing them (that is how the TypeScript
// build was dumped; its trees still carry the catalogs, which the dump splits off).
import { freezeRustWorld } from "../helpers/rustGoldenInputs";
import { toSortedModArgs } from "../../src/featureModArgs";
import * as fs from "node:fs";
import * as os from "node:os";
import { createHash } from "node:crypto";
import * as path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import { buildTechWorld } from "../helpers/techWorld";
import { DBNameToDBVersions, initializeAllSchemaForGame } from "../../src/schema";
import { getNativeBinding, resetNativeBindingForTests } from "../../src/native/loader";
import { asWritable } from "../helpers/writableAppData";
import { syncRustAppState } from "../helpers/rustAppState";
import { readPackFiles, readSavedPack } from "../helpers/savedPack";
import { techSaveCases } from "../helpers/techSaveCases";

const state = vi.hoisted(() => ({
  userData: "",
  handlers: new Map<string, (...args: unknown[]) => unknown>(),
  listeners: new Map<string, (...args: unknown[]) => unknown>(),
  nextInt: 1,
}));

// The unique index of a new technology is random; a counter keeps the written tables comparable.
vi.mock("node:crypto", async (importOriginal) => ({
  ...(await importOriginal<typeof import("node:crypto")>()),
  randomInt: () => state.nextInt++,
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
const ROOT = path.join(os.tmpdir(), `whmm-tech-synthetic-${process.pid}`);
const GOLDEN_PATH = path.resolve(__dirname, "../fixtures/techSyntheticGolden.json");
const SAVES_GOLDEN_PATH = path.resolve(__dirname, "../fixtures/techSavesGolden.json");
const available = !!getNativeBinding() || env.WHMM_SYNTH_DUMP !== undefined;

interface Mod {
  [key: string]: unknown;
  path: string;
}
interface Loaded {
  call: (channel: string, ...args: unknown[]) => Promise<any>;
  send: (channel: string, ...args: unknown[]) => void;
  appData: any;
}

const loadFresh = async (userData: string, dataFolder: string, language = "en", english = false): Promise<Loaded> => {
  state.userData = userData;
  state.handlers.clear();
  state.listeners.clear();
  vi.resetModules();
  const { default: appData } = await import("../../src/appData");
  const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
  await (await import("../../src/schema")).initializeAllSchemaForGame("wh3");
  asWritable(appData).currentGame = "wh3";
  asWritable(appData).currentLanguage = language as never;
  asWritable(appData).isUsingEnglishLocalizations = english;
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: path.dirname(dataFolder),
    dataFolder,
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  } as never;
  asWritable(appData).allVanillaPackNames = new Set(["db.pack", "local_en.pack", "local_fr.pack"]);
  const webContents = { send: () => undefined, isDestroyed: () => false };
  const quiet = (explicit: Record<string, unknown>) =>
    new Proxy(explicit, {
      get: (target, property) => (property in target ? target[property as string] : () => undefined),
    });
  await syncRustAppState(userData);
  registerIpcMainListeners(quiet({ isDestroyed: () => false, webContents: quiet(webContents) }) as never, false);
  const event = { sender: webContents, reply: () => undefined };
  return {
    appData,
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

/** A snapshot: the TypeScript build answered live objects. */
const asObject = (answer: unknown) =>
  typeof answer === "string" ? JSON.parse(answer) : JSON.parse(JSON.stringify(answer));
/** Icon asset generations are not part of the answer. */
const normalise = (value: unknown) =>
  JSON.parse(JSON.stringify(value).replace(/whmm:\/\/icon\/\d+\//g, "whmm://icon/0/"));

const makeWorld = async (extraDbFiles?: Array<{ name: string; buffer: Buffer }>) => {
  fs.rmSync(ROOT, { recursive: true, force: true });
  await initializeAllSchemaForGame("wh3");
  return buildTechWorld(
    ROOT,
    (name) => {
      const versions = DBNameToDBVersions.wh3[name];
      if (!versions?.length) throw new Error(`no schema for ${name}`);
      return versions[0];
    },
    extraDbFiles,
  );
};

/** An empty table with an older version in `db.pack`: saves must write that version, not the newest one. */
const olderVersionTable = [
  {
    name: "db\\technology_nodes_tables\\zz_old",
    buffer: Buffer.from([0xfc, 0xfd, 0xfe, 0xff, 2, 0, 0, 0, 1, 0, 0, 0, 0]),
  },
];

const CATALOG_FIELDS = ["allTechnologies", "allTechnologyIcons", "allEffects"] as const;
/** Sets, every tree and the catalog (split off the retired TypeScript trees, which carried it). */
const reads = async (loaded: Loaded, mods: Mod[]) => {
  loaded.appData.enabledMods = mods;
  const sets = asObject(await loaded.call("getTechnologyNodeSets")) as Array<{ key: string }>;
  const trees: Record<string, unknown> = {};
  let catalog: unknown;
  for (const { key } of sets) {
    const tree = asObject(await loaded.call("getTechnologyTree", key));
    if (!tree) continue;
    if (CATALOG_FIELDS.some((field) => field in tree)) {
      catalog = Object.fromEntries(CATALOG_FIELDS.map((field) => [field, tree[field]]));
      for (const field of CATALOG_FIELDS) delete tree[field];
    }
    trees[key] = tree;
  }
  if (catalog === undefined) catalog = asObject(await loaded.call("getTechnologyCatalog"));
  return normalise({ sets, trees, catalog, missing: (await loaded.call("getTechnologyTree", "no_such_set")) ?? null });
};

const sha = (buffer: Buffer | undefined) => (buffer ? createHash("sha256").update(buffer).digest("hex") : "none");
/** The rows of a written loc file: key and text, in file order. */
const locRows = (buffer: Buffer | undefined) => {
  if (!buffer) return [];
  const count = buffer.readInt32LE(10);
  const rows: string[] = [];
  let offset = 14;
  const readText = () => {
    const length = buffer.readUInt16LE(offset);
    const text = buffer.toString("utf16le", offset + 2, offset + 2 + length * 2);
    offset += 2 + length * 2;
    return text;
  };
  for (let i = 0; i < count; i++) {
    const key = readText();
    const text = readText();
    rows.push(`${key}=${text}`);
    offset += 1;
  }
  return rows;
};
/** The pack a save wrote: each file's name and content hash. */
const writtenSummary = (packPath: string | undefined) => {
  if (!packPath) return [];
  const { files } = readPackFiles(packPath);
  return [
    {
      pack: path.basename(packPath),
      files: files.map((file) => `${file.name}=${sha(file.buffer)}`).sort(),
      locs: files.filter((file) => file.name.endsWith(".loc")).map((file) => locRows(file.buffer)),
    },
  ];
};

/** The backend's test counter for unique indexes goes on after the ones the pack used, across saves. */
const advanceUniqueIndex = (packPath: string) => {
  const used = readSavedPack(packPath).files.flatMap((file) =>
    file.rows.flatMap((row) => [...row.matchAll(/unique_index=(\d+)/g)].map((match) => Number(match[1]))),
  );
  env.WHMM_TEST_TECH_UNIQUE_INDEX = `${Math.max(Number(env.WHMM_TEST_TECH_UNIQUE_INDEX), ...used.map((n) => n + 1))}`;
};

/** `saveTechnologyChanges` and `saveTechnologyPack` against the loaded model, in a fresh pack folder. */
const saves = async (loaded: Loaded, mods: Mod[], outDir: string) => {
  loaded.appData.enabledMods = mods;
  fs.mkdirSync(outDir, { recursive: true });
  env.WHMM_TEST_TECH_UNIQUE_INDEX = "1000";
  const results: Record<string, unknown> = {};
  const note = (name: string, answer: any) => {
    if (answer.success) advanceUniqueIndex(answer.packPath);
    results[name] = {
      answer: JSON.parse(JSON.stringify(answer, (key, value) => (key === "packPath" ? undefined : value))),
      written: writtenSummary(answer.success ? answer.packPath : undefined),
    };
  };
  const save = async (channel: string, input: { packDirectory: string; packName: string; [key: string]: unknown }) => {
    await loaded.call("getTechnologyModelKey");
    const missing = path.join(outDir, "missing");
    await expect(loaded.call(channel, { ...input, packDirectory: missing })).resolves.toEqual({
      success: false,
      error: expect.stringMatching(/Pack save failed/),
    });
    expect(fs.existsSync(missing)).toBe(false);
    const result = await loaded.call(channel, input);
    expect(result).toMatchObject({
      success: true,
      packName: input.packName + ".pack",
      packPath: path.join(outDir, input.packName + ".pack"),
    });
    return result;
  };
  const effects = [
    { effectKey: "e_atk", localizedKey: "Strike", value: "5" },
    { effectKey: "e_modonly", localizedKey: "m", value: "-2" },
    { effectKey: "e_hp", localizedKey: "h" },
  ];
  note(
    "changes",
    await save("saveTechnologyChanges", {
      setKey: "set_a",
      packName: "tech_changes",
      packDirectory: outDir,
      tableNameOverride: "tt",
      changedNodes: [
        { nodeKey: "n_a2", tier: 3, indent: 1 },
        { nodeKey: "n_a3", tier: 2, indent: 2 },
      ],
      changedLinks: [
        {
          parentKey: "n_a1",
          childKey: "n_a3",
          parentLinkPosition: 2,
          childLinkPosition: 0,
          parentLinkPositionOffset: 0.25,
          childLinkPositionOffset: 0,
          initialDescentTiers: 0,
          visibleInUi: false,
        },
      ],
      hiddenTechnologies: [
        { technologyKey: "t_two", isHidden: true },
        { technologyKey: "t_three", isHidden: false },
      ],
      newNodes: [
        {
          nodeKey: "n_new1",
          technologyKey: "t_brand",
          displayName: "Brand",
          tier: 2,
          indent: 3,
          setKey: "set_a",
          requiredParents: 1,
          researchPointsRequired: 120,
          isHidden: false,
          pixelOffsetX: 1,
          pixelOffsetY: 2,
          shortDescription: "short",
          longDescription: "long",
          iconPath: "ui\\campaign ui\\technologies\\t1_icon.png",
          effects,
        },
        {
          nodeKey: "n_new2",
          technologyKey: "t_one",
          displayName: "Tech One (mod B)",
          tier: 4,
          indent: 3,
          setKey: "set_a",
          requiredParents: 0,
          researchPointsRequired: 100,
          isHidden: false,
          pixelOffsetX: 0,
          pixelOffsetY: 0,
        },
      ],
      deletedNodeKeys: ["n_a4"],
      deletedLinkKeys: ["n_a2|n_a4"],
      uiTabToNodes: { tab_civ: ["n_a1", "n_a2", "n_new1"], tab_mil: ["n_a3"] },
      editedNodes: [
        {
          nodeKey: "n_a3",
          technologyKey: "t_three",
          displayName: "Renamed Three",
          shortDescription: "S3",
          longDescription: "L3",
          effects,
          isHidden: false,
          iconPath: "ui\\campaign ui\\technologies\\t2_icon.png",
        },
        {
          nodeKey: "n_a1",
          technologyKey: "t_one",
          displayName: "Tech One (mod B)",
          effects: [{ effectKey: "e_atk", localizedKey: "x", value: "50" }],
        },
      ],
    }),
  );
  const tree = asObject(await loaded.call("getTechnologyTree", "set_a"));
  const nodes = (tree.nodes as Array<Record<string, any>>).map((n) => ({
    nodeKey: n.nodeKey,
    technologyKey: n.technologyKey,
    setKey: n.setKey,
    tier: n.tier,
    indent: n.indent,
    requiredParents: n.requiredParents,
    campaignKey: n.campaignKey,
    factionKey: n.factionKey,
    pixelOffsetX: n.pixelOffsetX,
    pixelOffsetY: n.pixelOffsetY,
    optionalUiGroup: n.optionalUiGroup,
    researchPointsRequired: n.researchPointsRequired,
    buildingLevel: n.buildingLevel,
    displayName: n.localizedName,
    shortDescription: n.shortDescription,
    longDescription: n.longDescription,
    iconPath: n.iconPath,
    isHidden: n.isHidden,
    effects: n.effects,
  }));
  const wholeTree = {
    packName: "tech_clone",
    packDirectory: outDir,
    tableNameOverride: "tc",
    nodes,
    links: tree.links,
    uiTabToNodes: tree.uiTabToNodes,
    uiGroupBounds: tree.uiGroupBounds,
  };
  note(
    "cloneSet",
    await save("saveTechnologyPack", {
      ...wholeTree,
      setKey: "set_a",
      technologyNodeSetOverride: "set_clone",
      cloneTechnologies: true,
      nodeKeyTemplate: "${prefix}_node_${nodeSet}_${row}_${column}",
    }),
  );
  const edited = nodes.map((n, i) =>
    i === 0
      ? {
          ...n,
          displayName: "Tech One edited",
          shortDescription: "new short",
          tier: 5,
          effects: [{ effectKey: "e_hp", localizedKey: "h", value: "9" }],
        }
      : n,
  );
  note(
    "sameSet",
    await loaded.call("saveTechnologyPack", {
      ...wholeTree,
      packName: "tech_same",
      tableNameOverride: "ts",
      setKey: "set_a",
      nodes: edited,
    }),
  );
  note(
    "newSet",
    await loaded.call("saveTechnologyPack", {
      ...wholeTree,
      packName: "tech_newset",
      tableNameOverride: "tn",
      setKey: "set_unknown",
      nodes: nodes.map((n) => ({ ...n, setKey: "set_unknown" })),
      links: [],
      uiTabToNodes: {},
      uiGroupBounds: [],
    }),
  );
  // a model the backend lost is rejected before anything is written; it is rebuilt once and the save repeated
  await loaded.call("getTechnologyModelKey");
  (await import("../../src/backend/main")).getMainBackend().releaseMemory?.();
  await expect(
    loaded.call("saveTechnologyPack", { ...wholeTree, setKey: "set_a", packName: "lost_model" }),
  ).resolves.toMatchObject({ success: true, packName: "lost_model.pack" });
  return normalise(results);
};

describe.skipIf(!available)("technology data on a synthetic world", () => {
  afterEach(() => {
    delete env.WHMM_NATIVE;
    resetNativeBindingForTests();
  });

  it("writes the frozen save packs", async () => {
    const world = await makeWorld(olderVersionTable);
    const [a, b] = world.mods.map(toMod);
    const userData = path.join(ROOT, "userdata-saves-golden");
    const out = path.join(ROOT, "out-golden");
    fs.mkdirSync(userData, { recursive: true });
    fs.mkdirSync(out, { recursive: true });
    const loaded = await loadFresh(userData, world.dataFolder);
    loaded.appData.enabledMods = [a, b];
    const tree = asObject(await loaded.call("getTechnologyTree", "set_a"));
    const clock = vi.spyOn(Date, "now").mockReturnValue(1700000000000);
    const portable = (value: unknown) =>
      JSON.parse(JSON.stringify(value).split(JSON.stringify(ROOT).slice(1, -1)).join("<root>").replace(/\\\\/g, "/"));

    const results: Record<string, unknown> = {};
    try {
      freezeRustWorld("techSaves", ROOT, ["game", "mods"], {
        mods: toSortedModArgs([a, b]),
        cases: techSaveCases.map((c) => ({ ...c, data: typeof c.data === "function" ? c.data(tree) : c.data })),
      });
      for (const { name, channel, data, prefix, uniqueIndexBase } of techSaveCases) {
        asWritable(loaded.appData).moddersPrefix = prefix ?? "";
        await syncRustAppState(userData);
        state.nextInt = uniqueIndexBase ?? 1000;
        env.WHMM_TEST_TECH_UNIQUE_INDEX = `${state.nextInt}`;
        const answer = await loaded.call(channel, {
          packName: name,
          packDirectory: out,
          ...(typeof data === "function" ? data(tree) : data),
        });
        results[name] = portable({ answer, pack: answer.success ? readSavedPack(answer.packPath) : undefined });
      }
      // no data folder: the first thing a save answers
      loaded.appData.gamesToGameFolderPaths.wh3 = { ...loaded.appData.gamesToGameFolderPaths.wh3, dataFolder: "" };
      await syncRustAppState(userData);
      for (const channel of ["saveTechnologyPack", "saveTechnologyChanges"]) {
        results[`${channel}_no_data_folder`] = await loaded.call(channel, { packName: "x" });
      }
    } finally {
      clock.mockRestore();
      delete env.WHMM_TEST_TECH_UNIQUE_INDEX;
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

  it("builds the frozen answers and saves the frozen packs", async () => {
    const world = await makeWorld();
    const [a, b, c] = world.mods.map(toMod);
    const scenarios: Record<string, { mods: Mod[]; language?: string; english?: boolean }> = {
      vanilla: { mods: [] },
      all: { mods: [a, b, c] },
      reversedInput: { mods: [c, b, a] },
      aOnly: { mods: [a] },
      bOnly: { mods: [b] },
      plainOnly: { mods: [c] },
      french: { mods: [a, b], language: "fr" },
      frenchEnglish: { mods: [a, b], language: "fr", english: true },
    };
    // the payloads of `saves`, filled as it runs
    const sent: { channel: string; data: unknown }[] = [];
    const results: Record<string, unknown> = {};
    for (const [name, scenario] of Object.entries(scenarios)) {
      const userData = path.join(ROOT, `userdata-${name}`);
      fs.mkdirSync(userData, { recursive: true });
      const loaded = await loadFresh(userData, world.dataFolder, scenario.language, scenario.english);
      results[name] = await reads(loaded, scenario.mods);
    }
    // a second model on the same user data (the vanilla core cache is read) answers the same
    const warmData = path.join(ROOT, "userdata-all");
    expect(await reads(await loadFresh(warmData, world.dataFolder), [a, b, c]), "warm").toEqual(results.all);
    // saves, then a read on the same process: the save dropped the model, the rebuilt one answers the same
    for (const name of ["userdata-saves", "userdata-saves2"]) fs.mkdirSync(path.join(ROOT, name), { recursive: true });
    const savesLoaded = await loadFresh(path.join(ROOT, "userdata-saves"), world.dataFolder);
    try {
      const call = savesLoaded.call;
      savesLoaded.call = (channel, ...args) => {
        const data = args[0] as { packDirectory?: string } | undefined;
        if (channel.startsWith("saveTechnology") && !data?.packDirectory?.endsWith("missing"))
          sent.push({ channel, data: JSON.parse(JSON.stringify(data)) });
        return call(channel, ...args);
      };
      results.saves = await saves(savesLoaded, [a, b], path.join(ROOT, "out"));
      freezeRustWorld("tech", ROOT, ["game", "mods"], {
        scenarios: Object.fromEntries(
          Object.entries(scenarios).map(([name, s]) => [
            name,
            { mods: toSortedModArgs(s.mods), language: s.language ?? "en", english: !!s.english },
          ]),
        ),
        saves: sent,
      });
    } finally {
      delete env.WHMM_TEST_TECH_UNIQUE_INDEX;
    }
    const readBefore = await reads(await loadFresh(path.join(ROOT, "userdata-saves2"), world.dataFolder), [a, b]);
    expect(await reads(savesLoaded, [a, b]), "after the saves").toEqual(readBefore);
    fs.rmSync(ROOT, { recursive: true, force: true });
    if (env.WHMM_SYNTH_DUMP) {
      fs.mkdirSync(env.WHMM_SYNTH_DUMP, { recursive: true });
      fs.writeFileSync(path.join(env.WHMM_SYNTH_DUMP, "tech-synthetic.json"), JSON.stringify(results));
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
      loaded.appData.enabledMods = [toMod(world.mods[0])];
      const addonError = /The Rust backend needs the WHMM native addon.*WHMM_NATIVE=off/;
      await expect(loaded.call("getTechnologyNodeSets")).rejects.toThrow(addonError);
      await expect(loaded.call("getTechnologyTree", "set_a")).rejects.toThrow(addonError);
      await expect(loaded.call("getTechnologyCatalog")).rejects.toThrow(addonError);
      await expect(
        loaded.call("saveTechnologyChanges", {
          setKey: "set_a",
          packName: "p",
          packDirectory: ROOT,
          changedNodes: [],
          changedLinks: [],
          hiddenTechnologies: [],
        }),
      ).resolves.toMatchObject({ success: false });
      fs.rmSync(ROOT, { recursive: true, force: true });
    },
    120_000,
  );
});
