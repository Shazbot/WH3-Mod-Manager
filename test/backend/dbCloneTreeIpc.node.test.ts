// `buildDBReferenceTree` and `buildDBIndirectReferences` through the real handlers, preload and addon: direct,
// indirect and expanded trees, an undefined result, lone surrogates, deep trees and the addon-off error.
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { deserialize, serialize } from "node:v8";
import { afterEach, describe, expect, it, vi } from "vitest";
import { getNativeBinding } from "../../src/native/loader";
import { compress } from "../../src/native/zstd";
import { serializeDbTable } from "../../src/packCore/dbCodec";
import type { DBField, DBVersion, Field } from "../../src/packFileTypes";
import { writeRawPack } from "../../src/packCore/packFile";
import { asWritable } from "../helpers/writableAppData";
import { createFeatureAddonStub } from "../helpers/fakeFeatureAddon";
import { syncRustAppState } from "../helpers/rustAppState";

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
  return { handlers, listeners, rendererListeners, sent, webContents, event, userData: "", schemaPath: "" };
});

/** The vanilla DB and loc cache ensure commands (Rust-owned since S9-4) answer with a confirmed stub path. */
const cacheEnsureStub = (name: string, argsJson: string): string | undefined => {
  if (name !== "vanilla_db_cache_ensure" && name !== "vanilla_loc_cache_ensure") return undefined;
  const args = JSON.parse(argsJson) as { game: string; userDataPath: string };
  return JSON.stringify({
    status: "opened",
    path: `${args.userDataPath}\\${name === "vanilla_db_cache_ensure" ? `vanilla-db-cache-${args.game}.bin` : `vanilla-loc-cache-${args.game}-stub.bin`}`,
    identity:
      name === "vanilla_db_cache_ensure" ? { game: args.game, dbPackPath: "db.pack", schemaHash: "stub" } : "stub",
  });
};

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

const env = process.env;
const metadata = {
  game: "wh3" as const,
  byteMask: 3,
  refFileCount: 0,
  headerBuffer: Buffer.from([255, 255, 255, 127]),
  dependencies: [],
};
const field = (name: string, ref: string[] | null): DBField => ({
  name,
  field_type: "StringU16",
  is_reference: ref,
  is_key: false,
  default_value: "",
  is_filename: false,
  description: "",
  ca_order: 0,
  is_bitwise: 0,
  enum_values: {},
});
/** `a.b -> b.key`, and a chain `c.next -> c.key`. Every field is a StringU16. */
const definitions: Record<string, DBVersion> = {
  a_tables: { version: 0, fields: [field("key", null), field("b", ["b", "key"])] },
  b_tables: { version: 0, fields: [field("key", null)] },
  c_tables: { version: 0, fields: [field("key", null), field("next", ["c", "key"])] },
};
const DEPTH = 1_500;
const SURROGATE = "\ud800";

const packed = (table: string, rows: string[][]) => ({
  name: `db\\${table}\\data__`,
  buffer: serializeDbTable(
    definitions[table],
    rows.map((row) => row.map((val): Field[] => [{ type: "String", val }])),
  ),
});

const node = (tableName: string, value: string, children: IViewerTreeNodeWithData[] = []): IViewerTreeNodeWithData => ({
  name: `${tableName} key : ${value}`,
  children,
  tableName,
  columnName: "key",
  value,
});

interface Fixture {
  dir: string;
  source: string;
  api: NonNullable<typeof window.api>;
  tree: (
    table: string,
    target: { row: number; col: number },
    options?: { refs?: DBCell[]; selected?: IViewerTreeNodeWithData[]; existing?: IViewerTreeNodeWithData },
  ) => Promise<IViewerTreeNodeWithData | undefined>;
}

/** The test's `appData`, for the fake addon: it answers captures from the world the test builds there. */
let appDataRef: typeof import("../../src/appData").default;
const featureAddon = (resolve?: Parameters<typeof createFeatureAddonStub>[0]["resolve"]) =>
  createFeatureAddonStub({
    appData: () => appDataRef as never,
    userData: () => state.userData,
    schemaPath: () => state.schemaPath,
    resolve,
  });

const makeFixture = async (options: { rustState?: boolean } = {}): Promise<Fixture> => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-db-clone-tree-ipc-"));
  state.userData = dir;
  state.schemaPath = path.join(dir, "schema_wh3.json.zst");
  await fs.writeFile(
    state.schemaPath,
    Buffer.from(
      await compress(
        Buffer.from(
          JSON.stringify({
            definitions: Object.fromEntries(Object.entries(definitions).map(([name, version]) => [name, [version]])),
          }),
        ),
      ),
    ),
  );
  const chain = Array.from({ length: DEPTH + 1 }, (_, i) => [`c${i}`, i === DEPTH ? "" : `c${i + 1}`]);
  const source = path.join(dir, "source.pack");
  await writeRawPack(
    source,
    [
      packed("a_tables", [
        ["a1", "b1"],
        [`a${SURROGATE}`, `b${SURROGATE}`],
      ]),
      packed("b_tables", [["b1"], [`b${SURROGATE}`]]),
      packed("c_tables", chain),
    ],
    metadata,
  );
  await writeRawPack(path.join(dir, "db.pack"), [], metadata);
  const { default: appData } = await import("../../src/appData");
  appDataRef = appData;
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
  if (options.rustState) await syncRustAppState(dir);
  vi.stubGlobal("window", {});
  await import("../../src/preload");
  const api = window.api!;
  const tree: Fixture["tree"] = (table, target, { refs = [], selected = [], existing } = {}) =>
    api.buildDBReferenceTree(
      source,
      { dbName: table, dbSubname: "", packPath: source } as DBTableSelection,
      target,
      refs,
      selected,
      existing,
    );
  return { dir, source, api, tree };
};

const cleanup = async (dir: string) => {
  const { getMainBackend } = await import("../../src/backend/main");
  getMainBackend().releaseMemory?.();
  await fs.rm(dir, { recursive: true, force: true });
};

afterEach(async () => {
  delete env.WHMM_NATIVE;
  vi.unstubAllGlobals();
  vi.resetModules();
  for (const map of [state.handlers, state.listeners, state.rendererListeners, state.sent]) map.clear();
});

/** The names of a nested tree in pre-order, with the flag of each (undefined when absent). */
const outline = (root: IViewerTreeNodeWithData) => {
  const lines: Array<[string, boolean | undefined]> = [];
  const stack = [root];
  while (stack.length > 0) {
    const current = stack.pop()!;
    lines.push([current.name, current.isIndirectRef]);
    for (let i = current.children.length - 1; i >= 0; i--) stack.push(current.children[i] as IViewerTreeNodeWithData);
  }
  return lines;
};

describe.skipIf(!getNativeBinding())("DB Clone tree through Electron IPC and the addon", () => {
  it("builds a direct tree and returns undefined where nothing is found", { timeout: 60_000 }, async () => {
    const fx = await makeFixture({ rustState: true });
    try {
      const tree = (await fx.tree("a_tables", { row: 0, col: 0 }))!;
      expect(tree).toEqual({
        name: "key",
        tableName: "",
        columnName: "",
        value: "",
        children: [
          {
            ...node("a_tables", "a1"),
            children: [
              {
                ...node("b_tables", "b1"),
                // `a.b` names `b1`, so the root row itself is an indirect reference of its child.
                children: [
                  {
                    name: "a_tables b : b1",
                    children: [],
                    tableName: "a_tables",
                    columnName: "b",
                    value: "b1",
                    isIndirectRef: true,
                  },
                ],
              },
            ],
          },
        ],
      });
      expect("isIndirectRef" in tree.children[0]).toBe(false);
      expect(await fx.tree("a_tables", { row: 99, col: 0 })).toBeUndefined();
      expect(await fx.tree("zz_tables", { row: 0, col: 0 })).toBeUndefined();
      expect(await fx.tree("start_pos_regions_tables", { row: 0, col: 0 })).toBeUndefined();
    } finally {
      await cleanup(fx.dir);
    }
  });

  it(
    "builds an expanded tree from existingTree and a selected start, and the indirect references",
    { timeout: 60_000 },
    async () => {
      const fx = await makeFixture({ rustState: true });
      try {
        const target = { row: -1, col: -1 };
        const plain = await fx.tree("c_tables", target, { selected: [node("c_tables", "c5")] });
        expect(outline(plain!)).toEqual([
          ["key", undefined],
          ["c_tables key : c5", undefined],
          ["c_tables key : c4", undefined],
          ["c_tables key : c3", true],
        ]);
        // A c5 that hangs under a c_tables node: the reference is skipped, c4 is reported as indirect instead.
        const existing: IViewerTreeNodeWithData = {
          ...node("c_tables", "x"),
          name: "x",
          children: [node("c_tables", "c5")],
        };
        const expanded = await fx.tree("c_tables", target, { selected: [node("c_tables", "c5")], existing });
        expect(outline(expanded!)).toEqual([
          ["key", undefined],
          ["c_tables key : c5", undefined],
          ["c_tables key : c4", true],
        ]);
        // Existing references are kept out of the result, a child without `children` is accepted.
        const noChildren = {
          name: "x",
          tableName: "c_tables",
          columnName: "key",
          value: "x",
        } as IViewerTreeNodeWithData;
        expect(
          outline((await fx.tree("c_tables", target, { selected: [node("c_tables", "c5")], existing: noChildren }))!),
        ).toEqual(outline(plain!));

        const found = await fx.api.buildDBIndirectReferences(fx.source, node("b_tables", "b1"), []);
        expect(found).toStrictEqual([
          {
            name: "a_tables b : b1",
            children: [],
            tableName: "a_tables",
            columnName: "b",
            value: "b1",
            isIndirectRef: true,
          },
        ]);
        expect(
          await fx.api.buildDBIndirectReferences(fx.source, node("b_tables", "b1"), [["a_tables", "b", "b1"]]),
        ).toEqual([]);
        expect(await fx.api.buildDBIndirectReferences(fx.source, node("start_pos_regions_tables", "x"), [])).toEqual(
          [],
        );
      } finally {
        await cleanup(fx.dir);
      }
    },
  );

  it(
    "keeps lone surrogates in names and values through the IPC clone, as the TypeScript tree did",
    { timeout: 60_000 },
    async () => {
      const fx = await makeFixture({ rustState: true });
      try {
        const tree = (await fx.tree("a_tables", { row: 1, col: 0 }))!;
        const root = tree.children[0] as IViewerTreeNodeWithData;
        expect(root.value).toBe(`a${SURROGATE}`);
        expect(root.name).toBe(`a_tables key : a${SURROGATE}`);
        expect((root.children[0] as IViewerTreeNodeWithData).value).toBe(`b${SURROGATE}`);
        const indirect = await fx.api.buildDBIndirectReferences(fx.source, node("b_tables", `b${SURROGATE}`), []);
        expect(indirect.map((n) => n.value)).toEqual([`b${SURROGATE}`]);
      } finally {
        await cleanup(fx.dir);
      }
    },
  );

  it(
    "returns a tree 1,500 levels deep like the in-process one, and reports how deep a nested tree can be cloned",
    { timeout: 120_000 },
    async () => {
      const fx = await makeFixture({ rustState: true });
      try {
        const { buildDBReferenceTree } = await import("../../src/DBClone");
        const direct = (await buildDBReferenceTree(
          fx.source,
          { dbName: "c_tables", dbSubname: "", packPath: fx.source } as DBTableSelection,
          { row: 0, col: 0 },
          [],
          [],
        ))!;
        let depth = 0;
        for (
          let cursor: IViewerTreeNodeWithData | undefined = direct;
          cursor;
          cursor = cursor.children[0] as IViewerTreeNodeWithData | undefined
        )
          depth++;
        // wrapper, root and DEPTH more levels, built and rebuilt without recursion.
        expect(depth).toBe(DEPTH + 2);
        // The wire to the renderer is unchanged: the handler returns this nested tree and V8's structured clone takes
        // it, with its own depth limit. The IPC call must behave exactly like cloning the in-process tree.
        const cloneOutcome = (value: unknown) => {
          try {
            deserialize(serialize(value));
            return "ok";
          } catch (error) {
            return (error as Error).constructor.name;
          }
        };
        const expected = cloneOutcome(direct);
        const viaIpc = await fx.tree("c_tables", { row: 0, col: 0 }).then(
          () => "ok",
          (error: Error) => error.constructor.name,
        );
        expect(viaIpc).toBe(expected);
        // Where the limit is for a tree-shaped value (object, array, object, ...), as before this change.
        let best = 0;
        for (const levels of [250, 500, 750, 1_000, 1_250, 1_500, 2_000, 3_000, 5_000, 10_000]) {
          let deep: { children: unknown[] } = { children: [] };
          for (let i = 1; i < levels; i++) deep = { children: [deep] };
          if (cloneOutcome(deep) !== "ok") break;
          best = levels;
        }
        console.info(
          `deepest nested tree v8.serialize clones here: ${best} levels; the ${depth}-level tree: ${expected}`,
        );
      } finally {
        await cleanup(fx.dir);
      }
    },
  );

  it(
    "fails with the addon error when the addon is off, without a TypeScript fallback",
    { timeout: 60_000 },
    async () => {
      const fx = await makeFixture();
      try {
        const loader = await import("../../src/native/loader");
        env.WHMM_NATIVE = "off";
        loader.resetNativeBindingForTests();
        await expect(fx.tree("a_tables", { row: 0, col: 0 })).rejects.toThrow(
          /needs the WHMM native addon.*WHMM_NATIVE=off/,
        );
        await expect(fx.api.buildDBIndirectReferences(fx.source, node("b_tables", "b1"), [])).rejects.toThrow(
          /needs the WHMM native addon.*WHMM_NATIVE=off/,
        );
      } finally {
        delete env.WHMM_NATIVE;
        (await import("../../src/native/loader")).resetNativeBindingForTests();
        await cleanup(fx.dir);
      }
    },
  );
});

describe.skipIf(!getNativeBinding())("DB Clone index confirmation through Electron IPC", () => {
  it("rejects a confirmed index replaced before Rust opens it", { timeout: 60_000 }, async () => {
    let replaceBeforeRust = false;
    const sentPaths: Array<string | null | undefined> = [];
    const modelResults = new Map<string, boolean>();
    // The Unit Viewer build is made inside Rust since T3c (no TypeScript call to intercept); `uv_tests.rs` covers its arguments.
    const models = new Set(["skills_build", "tech_build", "buildings_build", "ancillaries_build"]);
    vi.doMock("../../src/backend/native", async (importOriginal) => {
      const actual = await importOriginal<typeof import("../../src/backend/native")>();
      const { buildVanillaPackIndex, encodeVanillaPackIndex } = await import("../../src/vanillaPackIndex/format");
      return {
        ...actual,
        createNativeBackend: (...params: Parameters<typeof actual.createNativeBackend>) => {
          const backend = actual.createNativeBackend(...params);
          return {
            appCaptureFeature: backend.appCaptureFeature.bind(backend),
            appCaptureIndexRequest: backend.appCaptureIndexRequest.bind(backend),
            appConfirmedIndexNumber: backend.appConfirmedIndexNumber.bind(backend),
            appCacheGeneration: backend.appCacheGeneration.bind(backend),
            appInvalidateCacheGeneration: backend.appInvalidateCacheGeneration.bind(backend),
            commandNames: backend.commandNames.bind(backend),
            cancel: backend.cancel.bind(backend),
            releaseMemory: backend.releaseMemory?.bind(backend),
            command: async (name: string, args: string, requestId: string | null) => {
              const isModel = models.has(name);
              if (name === "db_clone_tree" || isModel || name === "global_search") {
                const { vanillaPackIndex, cacheOnly } = JSON.parse(args) as {
                  vanillaPackIndex: import("../../src/backend/bindings").VanillaPackIndexArg | null;
                  cacheOnly?: boolean;
                };
                if (!cacheOnly) sentPaths.push(vanillaPackIndex?.path);
                if (replaceBeforeRust && vanillaPackIndex?.path) {
                  const changed = buildVanillaPackIndex(
                    {
                      ...vanillaPackIndex.identity,
                      manifestSize: (vanillaPackIndex.identity.manifestSize ?? 0) + 1,
                      manifestMtimeMs: vanillaPackIndex.identity.manifestMtimeMs ?? 0,
                      packCount: vanillaPackIndex.identity.packCount ?? 0,
                    },
                    [{ packName: "extra.pack", fileNames: ["db\\b_tables\\data__", "script\\fixture.lua"] }],
                  );
                  await fs.writeFile(
                    vanillaPackIndex.path,
                    Buffer.from(await compress(encodeVanillaPackIndex(changed))),
                  );
                  const replacementTime = new Date(Date.now() - 60_000);
                  await fs.utimes(vanillaPackIndex.path, replacementTime, replacementTime);
                }
              }
              const json = await backend.command(name, args, requestId);
              if (isModel && !JSON.parse(args).cacheOnly) modelResults.set(name, JSON.parse(json).degraded);
              return json;
            },
          };
        },
      };
    });
    const fx = await makeFixture({ rustState: true });
    try {
      const { default: appData } = await import("../../src/appData");
      asWritable(appData).allVanillaPackNames = new Set(["db.pack", "extra.pack"]);
      await syncRustAppState(fx.dir);
      await fs.writeFile(path.join(fx.dir, "manifest.txt"), "db.pack\nextra.pack\n");
      await writeRawPack(fx.source, [packed("a_tables", [["a1", "extra"]])], metadata);
      await writeRawPack(
        path.join(fx.dir, "extra.pack"),
        [packed("b_tables", [["extra"]]), { name: "script\\fixture.lua", buffer: Buffer.from("whmm_needle") }],
        metadata,
      );
      const confirmed = await fx.tree("a_tables", { row: 0, col: 0 });
      expect(confirmed?.children[0].children.map((child) => (child as IViewerTreeNodeWithData).value)).toContain(
        "extra",
      );

      replaceBeforeRust = true;
      const fallback = await fx.tree("a_tables", { row: 0, col: 0 });
      expect(sentPaths).toEqual(Array(2).fill(path.join(fx.dir, "vanilla-pack-index-wh3.bin")));
      expect(fallback?.children[0].children).toEqual([]);

      const invoke = (channel: string, ...args: unknown[]) =>
        Promise.resolve(state.handlers.get(channel)!(state.event, ...args));
      state.listeners.get("requestSkillsData")!(state.event, []);
      await vi.waitFor(() => expect(modelResults.get("skills_build")).toBe(true));
      await invoke("getTechnologyModelKey");
      await invoke("getBuildingsCaiRows", [], "chain");
      await invoke("getAncillariesDetail", [], "item");
      expect(modelResults).toEqual(new Map([...models].map((name) => [name, true])));
      expect(sentPaths).toEqual(Array(6).fill(path.join(fx.dir, "vanilla-pack-index-wh3.bin")));

      asWritable(appData).allMods = [{ name: "fixture.pack", path: fx.source } as Mod];
      const search = (searchId: string) =>
        invoke("runGlobalSearch", {
          searchId,
          query: "whmm_needle",
          caseSensitive: false,
          regex: false,
          kinds: { db: false, loc: false, text: true, rigidModel: false },
          sources: [{ kind: "vanilla" }],
        });
      replaceBeforeRust = false;
      await expect(search("confirmed")).resolves.toMatchObject({ success: true, counts: { text: 1 } });
      replaceBeforeRust = true;
      await expect(search("replaced")).resolves.toMatchObject({ success: true, results: [], counts: { text: 0 } });
      expect(sentPaths.slice(-2)).toEqual(Array(2).fill(path.join(fx.dir, "vanilla-pack-index-wh3.bin")));
    } finally {
      await cleanup(fx.dir);
      vi.doUnmock("../../src/backend/native");
    }
  });
});

describe.skipIf(!getNativeBinding())("technology saves through Electron IPC", () => {
  it(
    "keeps all save-view reads on one model when a same-signature rebuild becomes eligible",
    { timeout: 60_000 },
    async () => {
      let confirmation: number | undefined;
      let buildCount = 0;
      let currentModel = 0;
      const queriedModels: number[] = [];
      let releaseFirstRead!: () => void;
      const firstRead = new Promise<void>((resolve) => (releaseFirstRead = resolve));
      let enteredFirstRead!: () => void;
      const started = new Promise<void>((resolve) => (enteredFirstRead = resolve));
      const command = vi.fn(async (name: string, args: string) => {
        if (name === "tech_build") {
          currentModel = ++buildCount;
          return JSON.stringify({ signature: "shared-signature", iconLoadPlan: [], degraded: buildCount === 1 });
        }
        if (name === "tech_node_sets" || name === "tech_query") {
          const captured = currentModel;
          if (name === "tech_node_sets") {
            enteredFirstRead();
            await firstRead;
          }
          queriedModels.push(captured);
          return name === "tech_node_sets" ? "[]" : "{}";
        }
        const ensured = cacheEnsureStub(name, args);
        if (ensured) return ensured;
        throw new Error(`Unexpected backend command ${name} with ${args}`);
      });
      const featureStub = featureAddon();
      vi.doMock("../../src/backend/native", () => ({
        createNativeBackend: () => ({
          ...featureStub.methods,
          command: async (name: string, args: string) => (await featureStub.command(name, args)) ?? command(name, args),
          cancel: () => undefined,
          commandNames: () => [],
        }),
        logToConsole: () => undefined,
      }));
      vi.doMock("../../src/backend/featureInputs", async (importOriginal) => ({
        ...(await importOriginal<typeof import("../../src/backend/featureInputs")>()),
        prepareFeatureInputs: async () => ({
          inputs: { sortedMods: [], vanillaPackPaths: [], vanillaPackIndex: null },
        }),
      }));
      vi.doMock("../../src/vanillaPackIndex/main", async (importOriginal) => ({
        ...(await importOriginal<typeof import("../../src/vanillaPackIndex/main")>()),
        getConfirmedMainVanillaPackIndexNumber: () => confirmation,
      }));
      const fx = await makeFixture();
      try {
        const save = Promise.resolve(state.handlers.get("saveTechnologyPack")!(state.event, { packName: "" }));
        await Promise.race([
          started,
          save.then((result) => {
            throw new Error(JSON.stringify(result));
          }),
        ]);
        expect(buildCount).toBe(1);
        confirmation = 1;
        const read = Promise.resolve(state.handlers.get("getTechnologyModelKey")!(state.event));
        // Let the competing build reach the queue while the first save read remains in flight.
        await new Promise<void>((resolve) => setImmediate(resolve));
        releaseFirstRead();
        await expect(save).resolves.toMatchObject({ success: false, error: "Pack name is required" });
        await expect(read).resolves.toBe("shared-signature:0");
        expect(queriedModels).toHaveLength(12);
        expect(new Set(queriedModels)).toEqual(new Set([1]));
        expect(buildCount).toBe(2);
      } finally {
        releaseFirstRead();
        await cleanup(fx.dir);
        vi.doUnmock("../../src/vanillaPackIndex/main");
        vi.doUnmock("../../src/backend/featureInputs");
        vi.doUnmock("../../src/backend/native");
      }
    },
  );
});

describe.skipIf(!getNativeBinding())("campaign map index capture through Electron IPC", () => {
  it(
    "uses the original Buildings inputs even when the map index wait changes the game and the model must retry",
    { timeout: 60_000 },
    async () => {
      type IndexArg = import("../../src/backend/bindings").VanillaPackIndexArg;
      const buildings: import("../../src/backend/bindings").BuildingsBuildArgs[] = [];
      const maps: import("../../src/backend/bindings").EsfMapArgs[] = [];
      let releaseIndex!: (arg: IndexArg) => void;
      const indexWait = new Promise<IndexArg>((resolve) => (releaseIndex = resolve));
      let indexCalls = 0;
      const resolveIndex = vi.fn(async () => ({ arg: ++indexCalls === 1 ? await indexWait : null }));
      const command = vi.fn(async (name: string, args: string) => {
        if (name === "buildings_build") {
          buildings.push(JSON.parse(args));
          return JSON.stringify({
            ready: true,
            signature: `buildings-${buildings.length}`,
            iconGeneration: 1,
            diplomacyIcons: [],
            degraded: false,
          });
        }
        if (name === "esf_map") {
          maps.push(JSON.parse(args));
          if (maps.length === 1) {
            throw new Error(JSON.stringify({ code: "BUILDINGS_MODEL_STALE", message: "lost model" }));
          }
          return JSON.stringify({ payloadJson: "{}" });
        }
        const ensured = cacheEnsureStub(name, args);
        if (ensured) return ensured;
        throw new Error(`Unexpected backend command ${name}`);
      });
      const featureStub = featureAddon();
      vi.doMock("../../src/backend/native", () => ({
        createNativeBackend: () => ({
          ...featureStub.methods,
          command: async (name: string, args: string) => (await featureStub.command(name, args)) ?? command(name, args),
          cancel: () => undefined,
          commandNames: () => [],
        }),
        logToConsole: () => undefined,
      }));
      vi.doMock("../../src/vanillaPackIndex/main", async (importOriginal) => ({
        ...(await importOriginal<typeof import("../../src/vanillaPackIndex/main")>()),
        resolveMainVanillaPackIndex: resolveIndex,
      }));
      const fx = await makeFixture();
      try {
        const { default: appData } = await import("../../src/appData");
        asWritable(appData).allVanillaPackNames = new Set(["db.pack"]);
        asWritable(appData).currentLanguage = "en";
        const mods = [{ name: "original.pack", path: path.join(fx.dir, "original.pack"), loadOrder: 1 }];
        const originalModPath = mods[0].path;
        const result = Promise.resolve(state.handlers.get("getEsfMap")!(state.event, mods, "test_campaign"));
        await vi.waitFor(() => expect(resolveIndex).toHaveBeenCalledTimes(1));
        asWritable(appData).currentGame = "rome2";
        asWritable(appData).currentLanguage = "fr";
        asWritable(appData).allVanillaPackNames = new Set(["other.pack"]);
        asWritable(appData).isUsingEnglishLocalizations = !appData.isUsingEnglishLocalizations;
        mods[0].path = path.join(fx.dir, "changed.pack");
        const index = {
          identity: { game: "wh3", dataFolder: fx.dir, manifestSize: 1, manifestMtimeMs: 2, packCount: 1 },
          path: null,
        };
        releaseIndex(index);
        await expect(result).resolves.toBe('{"success":true,"map":{}}');
        expect(resolveIndex).toHaveBeenCalledTimes(1);
        expect(buildings).toHaveLength(2);
        for (const build of buildings) {
          expect(build).toMatchObject({
            game: "wh3",
            language: "en",
            cacheOnly: true,
            vanillaPackIndex: null,
            mods: [{ path: originalModPath }],
          });
        }
        expect(maps).toHaveLength(2);
        for (const map of maps) {
          expect(map.build).toMatchObject({
            game: "wh3",
            dataFolder: fx.dir,
            vanillaPackIndex: index,
            mods: [{ path: originalModPath }],
          });
        }
      } finally {
        releaseIndex({
          identity: { game: "wh3", dataFolder: fx.dir, manifestSize: 1, manifestMtimeMs: 2, packCount: 1 },
          path: null,
        });
        await cleanup(fx.dir);
        vi.doUnmock("../../src/vanillaPackIndex/main");
        vi.doUnmock("../../src/backend/native");
      }
    },
  );
});

describe.skipIf(!getNativeBinding())("degraded model handles through Electron IPC", () => {
  it.each([
    { feature: "tech", handler: "getTechnologyNodeSets", args: [], query: "tech_node_sets" },
    // The Unit Viewer's handle is Rust's since T3c: `handles.rs` and `uv_tests.rs` cover its degraded rebuild and cooldown.
    { feature: "buildings", handler: "getBuildingsCaiRows", args: [[], "chain"], query: "buildings_cai_rows" },
    { feature: "ancillaries", handler: "getAncillariesDetail", args: [[], "item"], query: "ancillaries_detail" },
  ])(
    "$feature keeps its old handle for 30 seconds after a failed rebuild",
    { timeout: 60_000 },
    async ({ feature, handler, args, query }) => {
      let confirmation: number | undefined;
      let attempts = 0;
      let clock = 0;
      const signatures: string[] = [];
      const fullBuilds: unknown[] = [];
      let switchGame = () => {};
      let restoreGame = () => {};
      const fullIndexes: unknown[] = [];
      const quickIndexes: unknown[] = [];
      const resolveIndex = vi.fn(async () => {
        if (feature === "tech" && attempts === 0) switchGame();
        return {
          arg: {
            identity: { game: "wh3", dataFolder: state.userData, manifestSize: 1, manifestMtimeMs: 2, packCount: 1 },
            path: confirmation ? path.join(state.userData, "index.bin") : null,
          },
          confirmation,
        };
      });
      const command = vi.fn(async (name: string, argsJson: string) => {
        const arg = JSON.parse(argsJson);
        if (name === `${feature}_build`) {
          if (arg.cacheOnly) {
            quickIndexes.push(arg.vanillaPackIndex);
            if (attempts === 0) switchGame();
            return JSON.stringify({ ready: false });
          }
          if (attempts === 0) restoreGame();
          fullIndexes.push(arg.vanillaPackIndex);
          fullBuilds.push(arg);
          if (++attempts === 2) throw new Error("synthetic rebuild failure");
          return JSON.stringify({
            ready: true,
            signature: `model-${attempts}`,
            degraded: attempts === 1,
            iconLoadPlan: [],
            iconGeneration: 1,
            diplomacyIcons: [],
          });
        }
        if (name === query) {
          signatures.push(arg.signature);
          return name === "tech_node_sets" ? "[]" : "{}";
        }
        const ensured = cacheEnsureStub(name, argsJson);
        if (ensured) return ensured;
        throw new Error(`Unexpected backend command ${name}`);
      });
      const featureStub = featureAddon(async () => resolveIndex());
      vi.doMock("../../src/backend/native", () => ({
        createNativeBackend: () => ({
          ...featureStub.methods,
          command: async (name: string, args: string) => (await featureStub.command(name, args)) ?? command(name, args),
          cancel: () => undefined,
          commandNames: () => [],
        }),
        logToConsole: () => undefined,
      }));
      vi.doMock("../../src/vanillaPackIndex/main", async (importOriginal) => ({
        ...(await importOriginal<typeof import("../../src/vanillaPackIndex/main")>()),
        getConfirmedMainVanillaPackIndexNumber: () => confirmation,
        resolveMainVanillaPackIndex: resolveIndex,
      }));
      const fx = await makeFixture();
      const now = vi.spyOn(performance, "now").mockImplementation(() => clock);
      try {
        const { default: appData } = await import("../../src/appData");
        const enabledMod = { name: "original.pack", path: path.join(fx.dir, "original.pack") } as Mod;
        const originalModPath = enabledMod.path;
        const initialMods = [enabledMod];
        const initialPacks = new Set(["db.pack"]);
        const initialGame = appData.gamesToGameFolderPaths.wh3;
        const initialLanguage = "en";
        const initialEnglish = appData.isUsingEnglishLocalizations;
        asWritable(appData).allVanillaPackNames = initialPacks;
        asWritable(appData).currentLanguage = initialLanguage;
        asWritable(appData).enabledMods = initialMods;
        switchGame = () => {
          asWritable(appData).currentGame = "rome2";
          asWritable(appData).currentLanguage = "fr";
          asWritable(appData).isUsingEnglishLocalizations = !initialEnglish;
          asWritable(appData).allVanillaPackNames = new Set(["other.pack"]);
          enabledMod.path = path.join(fx.dir, "changed.pack");
          appData.gamesToGameFolderPaths.wh3 = { ...initialGame, dataFolder: path.join(fx.dir, "other") };
        };
        restoreGame = () => {
          asWritable(appData).currentGame = "wh3";
          asWritable(appData).currentLanguage = initialLanguage;
          asWritable(appData).isUsingEnglishLocalizations = initialEnglish;
          asWritable(appData).allVanillaPackNames = initialPacks;
          enabledMod.path = originalModPath;
          appData.gamesToGameFolderPaths.wh3 = initialGame;
        };
        const invoke = () =>
          Promise.resolve(
            state.handlers.get(handler)!(state.event, ...(args.length ? [initialMods, ...args.slice(1)] : [])),
          );
        await invoke();
        expect(fullBuilds[0]).toMatchObject({
          game: "wh3",
          language: "en",
          schemaPath: state.schemaPath,
          dbPackPath: path.join(fx.dir, "db.pack"),
          mods: [{ path: originalModPath }],
          ...(feature === "tech" ? { useEnglishLocalizations: initialEnglish } : {}),
        });
        await invoke();
        expect(attempts).toBe(1);

        confirmation = 1;
        await Promise.all([invoke(), invoke()]);
        expect(attempts).toBe(2);
        expect(signatures).toEqual(Array(4).fill("model-1"));

        confirmation = 2;
        clock = 29_999;
        await invoke();
        expect(attempts).toBe(2);
        expect(signatures[signatures.length - 1]).toBe("model-1");

        clock = 30_000;
        await Promise.all([invoke(), invoke()]);
        expect(attempts).toBe(3);
        expect(signatures.slice(-2)).toEqual(["model-3", "model-3"]);
        expect(fullIndexes).toEqual([
          expect.objectContaining({ path: null }),
          expect.objectContaining({ path: path.join(state.userData, "index.bin") }),
          expect.objectContaining({ path: path.join(state.userData, "index.bin") }),
        ]);
        expect(quickIndexes).toEqual(feature === "tech" ? [] : [null, null, null]);
        expect(resolveIndex).toHaveBeenCalledTimes(3);
        await invoke();
        expect(resolveIndex).toHaveBeenCalledTimes(3);
      } finally {
        restoreGame();
        now.mockRestore();
        await cleanup(fx.dir);
        vi.doUnmock("../../src/vanillaPackIndex/main");
        vi.doUnmock("../../src/backend/native");
      }
    },
  );
});

describe.skipIf(!getNativeBinding())("degraded Skills handle through Electron IPC", () => {
  it("keeps the selected subtype through a failed retry and the eventual rebuild", { timeout: 60_000 }, async () => {
    let confirmation: number | undefined;
    let attempts = 0;
    let clock = 0;
    const trees: Array<{ signature: string; subtype: string; subtypeIndex: number }> = [];
    const command = vi.fn(async (name: string, args: string) => {
      if (name === "skills_build") {
        if (++attempts === 2) throw new Error("synthetic rebuild failure");
        return JSON.stringify({
          signature: `model-${attempts}`,
          degraded: attempts === 1,
          defaultSubtype: "default",
          defaultIndex: 0,
          iconLoadPlan: [],
        });
      }
      if (name === "skills_tree") {
        trees.push(JSON.parse(args));
        return "{}";
      }
      if (name === "skills_query") return JSON.stringify({ setKey: "selected" });
      const ensured = cacheEnsureStub(name, args);
      if (ensured) return ensured;
      throw new Error(`Unexpected backend command ${name}`);
    });
    const featureStub = featureAddon();
    vi.doMock("../../src/backend/native", () => ({
      createNativeBackend: () => ({
        ...featureStub.methods,
        command: async (name: string, args: string) => (await featureStub.command(name, args)) ?? command(name, args),
        cancel: () => undefined,
        commandNames: () => [],
      }),
      logToConsole: () => undefined,
    }));
    vi.doMock("../../src/vanillaPackIndex/main", async (importOriginal) => ({
      ...(await importOriginal<typeof import("../../src/vanillaPackIndex/main")>()),
      getConfirmedMainVanillaPackIndexNumber: () => confirmation,
    }));
    const fx = await makeFixture();
    const now = vi.spyOn(performance, "now").mockImplementation(() => clock);
    try {
      const { default: appData } = await import("../../src/appData");
      const request = () => state.listeners.get("requestSkillsData")!(state.event, []);
      const waitForTree = (length: number) => vi.waitFor(() => expect(trees).toHaveLength(length));
      request();
      await waitForTree(1);
      expect(trees[0]).toMatchObject({ signature: "model-1", subtype: "default" });

      appData.lastSkillsSelection = { currentSubtype: "selected", currentSubtypeIndex: 2 };
      confirmation = 1;
      request();
      await waitForTree(2);
      expect(attempts).toBe(2);

      confirmation = 2;
      clock = 29_999;
      request();
      await waitForTree(3);
      expect(attempts).toBe(2);
      expect(trees.slice(1)).toMatchObject([
        { signature: "model-1", subtype: "selected", subtypeIndex: 2 },
        { signature: "model-1", subtype: "selected", subtypeIndex: 2 },
      ]);

      clock = 30_000;
      request();
      await waitForTree(4);
      expect(attempts).toBe(3);
      expect(trees[3]).toMatchObject({ signature: "model-3", subtype: "selected", subtypeIndex: 2 });
    } finally {
      now.mockRestore();
      await cleanup(fx.dir);
      vi.doUnmock("../../src/vanillaPackIndex/main");
      vi.doUnmock("../../src/backend/native");
    }
  });
});

describe.skipIf(!getNativeBinding())("global search index capture through Electron IPC", () => {
  it("cancels while the index is resolving without starting the backend search", { timeout: 60_000 }, async () => {
    let finishIndex!: () => void;
    const indexWait = new Promise<void>((resolve) => (finishIndex = resolve));
    const resolveIndex = vi.fn(async () => {
      await indexWait;
      return { arg: null };
    });
    const command = vi.fn(async (name: string, argsJson: string) => {
      const ensured = cacheEnsureStub(name, argsJson);
      if (ensured) return ensured;
      throw new Error(`Unexpected backend command ${name}`);
    });
    const featureStub = featureAddon();
    vi.doMock("../../src/backend/native", () => ({
      createNativeBackend: () => ({
        ...featureStub.methods,
        command: async (name: string, args: string) => (await featureStub.command(name, args)) ?? command(name, args),
        cancel: () => undefined,
        commandNames: () => [],
      }),
      logToConsole: () => undefined,
    }));
    vi.doMock("../../src/vanillaPackIndex/main", async (importOriginal) => ({
      ...(await importOriginal<typeof import("../../src/vanillaPackIndex/main")>()),
      resolveMainVanillaPackIndex: resolveIndex,
    }));
    const fx = await makeFixture();
    try {
      const { default: appData } = await import("../../src/appData");
      asWritable(appData).allMods = [{ name: "fixture.pack", path: fx.source } as Mod];
      const result = Promise.resolve(
        state.handlers.get("runGlobalSearch")!(state.event, {
          searchId: "cancel-in-index",
          query: "needle",
          caseSensitive: false,
          regex: false,
          kinds: { db: false, loc: false, text: true, rigidModel: false },
          sources: [{ kind: "vanilla" }],
        }),
      );
      await vi.waitFor(() => expect(resolveIndex).toHaveBeenCalledTimes(1));
      state.listeners.get("cancelGlobalSearch")!(state.event);
      finishIndex();
      await expect(result).resolves.toMatchObject({ searchId: "cancel-in-index", canceled: true });
      expect(command).not.toHaveBeenCalled();
    } finally {
      finishIndex();
      await cleanup(fx.dir);
      vi.doUnmock("../../src/vanillaPackIndex/main");
      vi.doUnmock("../../src/backend/native");
    }
  });
});
