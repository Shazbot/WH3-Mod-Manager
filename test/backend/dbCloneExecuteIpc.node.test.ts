import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { deserialize, serialize } from "node:v8";
import { afterEach, describe, expect, it, vi } from "vitest";
import { getNativeBinding } from "../../src/native/loader";
import { compress } from "../../src/native/zstd";
import { serializeDbTable, serializePackFileDataToBuffer } from "../../src/packCore/dbCodec";
import { LocVersion, type AmendedSchemaField, type DBField, type DBVersion, type Field } from "../../src/packFileTypes";
import { writeRawPack } from "../../src/packCore/packFile";
import { asWritable } from "../helpers/writableAppData";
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

const metadata = {
  game: "wh3" as const,
  byteMask: 3,
  refFileCount: 0,
  headerBuffer: Buffer.from([255, 255, 255, 127]),
  dependencies: [],
};
const keyField: DBField = {
  name: "key",
  field_type: "StringU8",
  is_key: true,
  default_value: "",
  is_filename: false,
  is_reference: null,
  description: "",
  ca_order: 0,
  is_bitwise: 0,
  enum_values: {},
};
// `names_tables.id` is one of the game's numeric-ID columns; `linked` references the table's own key (schema file only).
const cloneSchema: DBVersion = {
  version: 0,
  fields: [
    keyField,
    { ...keyField, name: "id", field_type: "I32", is_key: false },
    { ...keyField, name: "linked", is_key: false, is_reference: ["names", "key"] },
  ],
  localised_fields: [{ ...keyField, name: "label" }],
  localised_key_order: [0],
};
const tableName = "names_tables";
const tablePath = "db\\names_tables\\data";
const strCell = (value: string): Field[] => [
  { type: "Int16", val: Buffer.byteLength(value) },
  { type: "String", val: value },
];
const dbBytes = (...rows: [string, number, string][]) =>
  serializeDbTable(
    cloneSchema,
    rows.map(([key, id, linked]) => [strCell(key), [{ type: "I32", val: id }], strCell(linked)]),
  );
const locBytes = (name: string, ...rows: [string, string][]) =>
  serializePackFileDataToBuffer({
    name,
    tableSchema: LocVersion,
    schemaFields: rows.flatMap(([key, text]) => [
      { type: "StringU16", fields: [{ type: "String", val: key }] },
      { type: "StringU16", fields: [{ type: "String", val: text }] },
      { type: "Boolean", fields: [{ type: "UInt8", val: 0 }] },
    ]),
  });

const node = (value: string): IViewerTreeNodeWithData => ({
  name: `${tableName} key : ${value}`,
  children: [],
  tableName,
  columnName: "key",
  value,
});

interface Fixture {
  dir: string;
  source: string;
  api: NonNullable<typeof window.api>;
  progress: DBDuplicationProgress[];
  clone: (options?: {
    rename?: string;
    destination?: "pack" | "memory";
    append?: boolean;
    packName?: string;
    sourcePath?: string;
  }) => Promise<DBCloneExecutionResult>;
}

const makeFixture = async (options: { withLoc?: boolean } = {}): Promise<Fixture> => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-db-clone-execute-"));
  state.userData = dir;
  state.schemaPath = path.join(dir, "schema_wh3.json.zst");
  await fs.writeFile(
    state.schemaPath,
    Buffer.from(await compress(Buffer.from(JSON.stringify({ definitions: { [tableName]: [cloneSchema] } })))),
  );
  const source = path.join(dir, "source.pack");
  const sourceLoc = "text\\db\\source.loc";
  await writeRawPack(source, [{ name: tablePath, buffer: dbBytes(["row_0", 6, "row_0"], ["row_1", 7, ""]) }], metadata);
  await writeRawPack(
    path.join(dir, "db.pack"),
    [{ name: tablePath, buffer: dbBytes(["vanilla_taken", 42, ""]) }],
    metadata,
  );
  if (options.withLoc !== false) {
    await writeRawPack(
      path.join(dir, "local_en.pack"),
      [{ name: sourceLoc, buffer: locBytes(sourceLoc, ["names_label_row_0", "Original label"]) }],
      metadata,
    );
  }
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
  // The app host captures the schema path from Rust state: point it at the fixture schema.
  process.env.WHMM_SCHEMA_DIR = dir;
  await syncRustAppState(dir);
  const main = new Proxy(
    { webContents: state.webContents, isDestroyed: () => false },
    { get: (target, key) => Reflect.get(target, key) ?? (() => undefined) },
  );
  registerIpcMainListeners(main as never, false);
  vi.stubGlobal("window", {});
  await import("../../src/preload");
  const api = window.api!;
  const progress: DBDuplicationProgress[] = [];
  api.setDBDuplicationProgress((_event, update) => progress.push(update));
  const selected = node("row_0");
  const clone: Fixture["clone"] = ({
    rename = "renamed",
    destination = "pack",
    append = false,
    packName = "clone_result",
    sourcePath,
  } = {}) =>
    api.executeDBDuplication(
      sourcePath ?? source,
      [selected.name],
      { [selected.name]: selected },
      { [selected.name]: rename },
      {},
      { name: "key", children: [selected], tableName: "", columnName: "", value: "" },
      { destination, isAppendSave: append, savePackedFileName: "cloned", savePackFileName: packName },
    );
  return { dir, source, api, progress, clone };
};

const cleanup = async (dir: string) => {
  const { getMainBackend } = await import("../../src/backend/main");
  getMainBackend().releaseMemory?.();
  await fs.rm(dir, { recursive: true, force: true });
};

const TERMINAL = ["done", "error", "canceled"];
const terminalCount = (progress: DBDuplicationProgress[]) =>
  progress.filter(({ stage }) => TERMINAL.includes(stage)).length;

const last = <T>(items: T[]): T | undefined => items[items.length - 1];

afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetModules();
  for (const map of [state.handlers, state.listeners, state.rendererListeners, state.sent]) map.clear();
});

describe.skipIf(!getNativeBinding())("DB Clone execution through Electron IPC and the addon", () => {
  it("sends the whole progress list once, with one terminal update last", { timeout: 60_000 }, async () => {
    const { dir, clone, progress } = await makeFixture();
    try {
      const result = await clone();
      expect(result).toEqual({ ok: true, outputPackPath: path.join(dir, "clone_result.pack") });
      expect(progress.map(({ stage, message, current, total }) => [stage, message, current, total])).toEqual([
        ["validating", "Preparing clone", undefined, undefined],
        ["validating", "Checking key collisions", 0, 1],
        ["validating", "Checking names_tables.key", 1, 1],
        ["discovering_indirect", "Discovering indirect references", 0, 1],
        ["discovering_indirect", "Processing names_tables.key", 1, 1],
        ["cloning", "Cloning names_tables", 1, 1],
        ["localizing", "Generating localization keys", 0, 1],
        ["localizing", "Generating localization keys", 1, 1],
        ["localizing", "Building localization rows", undefined, undefined],
        ["writing", "Writing pack file", undefined, undefined],
        ["done", "Clone completed", undefined, undefined],
      ]);
      expect(progress.filter(({ message }) => message === "Preparing clone")).toHaveLength(1);
      expect(terminalCount(progress)).toBe(1);
      expect(last(progress)?.stage).toBe("done");
    } finally {
      await cleanup(dir);
    }
  });

  it(
    "reports failures: a key collision with its message, a missing source without one, a failed write by throwing",
    { timeout: 60_000 },
    async () => {
      const { dir, clone, progress } = await makeFixture();
      try {
        const collision = await clone({ rename: "vanilla_taken" });
        expect(collision).toEqual({
          ok: false,
          error: "Key collision: names_tables.key already contains 'vanilla_taken'",
        });
        expect(last(progress)).toEqual({
          stage: "error",
          message: collision.error,
          current: undefined,
          total: undefined,
        });
        expect(terminalCount(progress)).toBe(1);

        progress.length = 0;
        const missing = await clone({ sourcePath: path.join(dir, "missing.pack") });
        expect(missing).toEqual({
          ok: false,
          error: `Could not read selected pack: ${path.join(dir, "missing.pack")}`,
        });
        expect(terminalCount(progress)).toBe(0);

        progress.length = 0;
        await fs.mkdir(path.join(dir, "blocked.pack"));
        const blocked = await clone({ packName: "blocked" });
        expect(blocked.ok).toBe(false);
        expect(blocked.error).toMatch(/^DB duplication failed: /);
        expect(last(progress)).toMatchObject({ stage: "error" });
        expect(terminalCount(progress)).toBe(1);
      } finally {
        await cleanup(dir);
      }
    },
  );

  it(
    "fails without a terminal update when the loc pack cannot be read, and works without a vanilla index",
    { timeout: 60_000 },
    async () => {
      const { dir, clone, progress } = await makeFixture({ withLoc: false });
      try {
        expect(await clone({ destination: "memory" })).toEqual({
          ok: false,
          error: "Could not read locale packs for localization keys",
        });
        expect(terminalCount(progress)).toBe(0);
        expect(last(progress)).toMatchObject({ stage: "localizing" });
      } finally {
        await cleanup(dir);
      }
    },
  );

  it(
    "returns the generated files of the memory destination to the Buildings and Ancillaries consumer",
    { timeout: 60_000 },
    async () => {
      const { dir, clone, progress } = await makeFixture();
      try {
        const result = await clone({ destination: "memory" });
        expect(result.ok).toBe(true);
        expect(last(progress)).toEqual({ stage: "done", message: "Generated rows are ready in the Buildings tab" });
        const files = result.generatedPackedFiles!;
        expect(files.map(({ name }) => name)).toEqual(["db\\names_tables\\cloned", "text\\db\\cloned.loc"]);
        const [db, loc] = files;
        expect(Object.keys(db)).toEqual(["name", "schemaFields", "version", "tableSchema", "file_size", "start_pos"]);
        expect(Object.keys(loc)).toEqual(["name", "schemaFields", "file_size", "version", "tableSchema", "start_pos"]);
        expect(db.start_pos).toBe(-1);
        expect(db.tableSchema!.fields.map(({ name }) => name)).toEqual(["key", "id", "linked"]);
        expect(db.tableSchema!.localised_fields?.map(({ name }) => name)).toEqual(["label"]);
        expect(loc.tableSchema).toEqual(LocVersion);
        const cells = db.schemaFields as AmendedSchemaField[];
        expect(cells.map((cell) => cell.name)).toEqual(["key", "id", "linked"]);
        expect(cells[0].resolvedKeyValue).toBe("renamed");
        expect(cells[2].resolvedKeyValue).toBe("renamed");
        // The bytes crossed the IPC structured clone intact: the whole file serialises to the file size.
        const dbFile = serializePackFileDataToBuffer(db);
        expect(db.file_size).toBe(dbFile.length);
        expect(dbFile).toEqual(dbBytes(["renamed", Number(cells[1].resolvedKeyValue), "renamed"]));
        const expectedLoc = locBytes("text\\db\\cloned.loc", ["names_label_renamed", "Original label"]);
        expect(loc.file_size).toBe(expectedLoc.length);
        expect(serializePackFileDataToBuffer(loc)).toEqual(expectedLoc);

        const { dbClonePackedFilesToBuildingsRows } = await import("../../src/buildingsData/dbCloneRows");
        const rows = dbClonePackedFilesToBuildingsRows(files);
        expect(rows.rows.map(({ table, values }) => [table, values.key])).toContainEqual([tableName, "renamed"]);
        expect(rows.tableSchemas[tableName]).toBe(db.tableSchema);
        expect(rows.rows.some(({ values }) => values.text === "Original label")).toBe(true);
      } finally {
        await cleanup(dir);
      }
    },
  );

  it("ignores a viewer edit staged on the source pack and leaves it staged", { timeout: 60_000 }, async () => {
    const { dir, clone, source } = await makeFixture();
    try {
      const { createMainCommands } = await import("../../src/backend/main");
      const commands = createMainCommands();
      const staged = dbBytes(["row_0", 99, "row_0"], ["row_1", 99, ""]);
      await commands.packStage({
        path: source,
        game: "wh3",
        operations: [{ kind: "upsertBytes", name: tablePath, bytesBase64: staged.toString("base64") }],
      });
      const before = await commands.packStaging({ path: source });
      const diskBefore = await fs.readFile(source);
      const memory = await clone({ destination: "memory" });
      expect(memory.ok).toBe(true);
      const cells = memory.generatedPackedFiles![0].schemaFields as AmendedSchemaField[];
      expect(Number(cells[1].resolvedKeyValue)).not.toBe(99);
      expect(await commands.packStaging({ path: source })).toEqual(before);
      expect(before.upserts.map(({ name }) => name)).toEqual([tablePath]);
      // The pack on disk is unchanged as well (a pack save would have applied the staged edit).
      expect(await fs.readFile(source)).toEqual(diskBefore);
      expect((await clone()).ok).toBe(true);
      expect(await commands.packStaging({ path: source })).toEqual(before);
      expect(await fs.readFile(source)).toEqual(diskBefore);
    } finally {
      await cleanup(dir);
    }
  });

  it(
    "replaces an existing pack by default and appends, keeping the earlier entries, when asked",
    { timeout: 60_000 },
    async () => {
      const { dir, clone } = await makeFixture();
      try {
        const { createMainCommands } = await import("../../src/backend/main");
        const commands = createMainCommands();
        const destination = path.join(dir, "clone_result.pack");
        const list = () => commands.packFilesList({ path: destination, game: "wh3" });
        expect((await clone({ rename: "first" })).ok).toBe(true);
        expect((await list()).sort()).toEqual(["db\\names_tables\\cloned", "text\\db\\cloned.loc"]);
        const readKey = async () => {
          const file = await commands.packReadFile({
            path: destination,
            game: "wh3",
            fileName: "db\\names_tables\\cloned",
            wantBytes: true,
          });
          return Buffer.from(file.bytesBase64!, "base64");
        };
        const first = await readKey();

        expect((await clone({ rename: "second" })).ok).toBe(true);
        expect((await list()).sort()).toEqual(["db\\names_tables\\cloned", "text\\db\\cloned.loc"]);
        expect((await readKey()).includes(Buffer.from("second"))).toBe(true);
        expect((await readKey()).includes(Buffer.from("first"))).toBe(false);

        expect((await clone({ rename: "third", append: true })).ok).toBe(true);
        const names = await list();
        expect(names).toHaveLength(4);
        expect(names).toContain("db\\names_tables\\cloned");
        expect(names).toContain("text\\db\\cloned.loc");
        expect((await readKey()).includes(Buffer.from("second"))).toBe(true);
        expect(first.length).toBeGreaterThan(0);
      } finally {
        await cleanup(dir);
      }
    },
  );

  it(
    "cancels before the command starts and again after the run, through the real handler",
    { timeout: 60_000 },
    async () => {
      const { dir, clone, progress, api } = await makeFixture();
      try {
        const pending = clone();
        api.cancelDBDuplication();
        expect(await pending).toEqual({ ok: false, error: "Canceled" });
        expect(progress).toEqual([
          { stage: "validating", message: "Preparing clone", current: undefined, total: undefined },
          { stage: "canceled", message: "Canceled", current: undefined, total: undefined },
        ]);
        await expect(fs.stat(path.join(dir, "clone_result.pack"))).rejects.toThrow();

        // A cancel with nothing running is ignored by the next run.
        api.cancelDBDuplication();
        progress.length = 0;
        expect((await clone()).ok).toBe(true);
        expect(last(progress)?.stage).toBe("done");
      } finally {
        await cleanup(dir);
      }
    },
  );
});
