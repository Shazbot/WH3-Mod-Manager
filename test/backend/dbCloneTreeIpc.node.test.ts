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
  // The app host captures the schema path from Rust state: point it at the fixture schema.
  process.env.WHMM_SCHEMA_DIR = dir;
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
    // The feature builds are made inside Rust (no TypeScript call to intercept); `uv_tests.rs` and `skills_tests.rs` cover
    // their arguments and the confirmation paths.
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
            commandNames: () => backend.commandNames().filter((name) => !name.startsWith("app_db_clone_")),
            cancel: backend.cancel.bind(backend),
            releaseMemory: backend.releaseMemory?.bind(backend),
            command: async (name: string, args: string, requestId: string | null) => {
              if (name === "db_clone_tree") {
                const { vanillaPackIndex } = JSON.parse(args) as {
                  vanillaPackIndex: import("../../src/backend/bindings").VanillaPackIndexArg | null;
                };
                sentPaths.push(vanillaPackIndex?.path);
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
              return backend.command(name, args, requestId);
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
    } finally {
      await cleanup(fx.dir);
      vi.doUnmock("../../src/backend/native");
    }
  });
});

describe.skipIf(!getNativeBinding())("Global Search through Electron IPC", () => {
  it("sends a replacement or cancellation to the shared host using the initiating window", async () => {
    let finish!: (value: string) => void;
    const run = vi.fn(
      (_args: string) =>
        new Promise<string>((resolve) => {
          finish = resolve;
        }),
    );
    const cancel = vi.fn((_args: string) => {
      finish(JSON.stringify(JSON.stringify({ searchId: "cancel-in-index", canceled: true })));
      return "null";
    });
    const featureStub = featureAddon();
    vi.doMock("../../src/backend/native", () => ({
      createNativeBackend: () => ({
        ...featureStub.methods,
        command: async (name: string, args: string) => {
          if (name === "app_run_desktop_search") return run(args);
          if (name === "app_cancel_desktop_search") return cancel(args);
          return (await featureStub.command(name, args)) ?? cacheEnsureStub(name, args);
        },
        cancel: () => undefined,
        commandNames: () => ["app_run_desktop_search", "app_cancel_desktop_search"],
      }),
      logToConsole: () => undefined,
    }));
    const fx = await makeFixture();
    try {
      const request = {
        searchId: "cancel-in-index",
        query: "needle",
        caseSensitive: false,
        regex: false,
        kinds: { db: false, loc: false, text: true, rigidModel: false },
        sources: [{ kind: "vanilla" }],
      };
      const result = Promise.resolve(state.handlers.get("runGlobalSearch")!(state.event, request));
      await vi.waitFor(() =>
        expect(run).toHaveBeenCalledWith(JSON.stringify({ requestJson: JSON.stringify(request), viewer: false })),
      );
      state.listeners.get("cancelGlobalSearch")!(state.event);
      await expect(result).resolves.toMatchObject({ searchId: "cancel-in-index", canceled: true });
      expect(cancel).toHaveBeenCalledWith(JSON.stringify({ viewer: false }));
    } finally {
      await cleanup(fx.dir);
      vi.doUnmock("../../src/backend/native");
    }
  });
});
