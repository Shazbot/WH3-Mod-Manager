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

const table = { dbName: "viewer_ipc_tables", dbSubname: "data" };
const tablePath = "db\\viewer_ipc_tables\\data";
const textPath = "script\\preview.lua";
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
const schema: DBVersion = {
  version: 0,
  fields: [keyField, { ...keyField, name: "amount", field_type: "I32", is_key: false }],
};

const openPreload = async () => {
  vi.stubGlobal("window", {});
  await import("../../src/preload");
  return window.api!;
};

const dbTableBytes = (count: number, amount: number) => {
  const header = Buffer.alloc(5);
  header[0] = 1;
  header.writeInt32LE(count, 1);
  const rows = Array.from({ length: count }, (_, index) => {
    const name = Buffer.from("row_" + index);
    const row = Buffer.alloc(2 + name.length + 4);
    row.writeUInt16LE(name.length);
    name.copy(row, 2);
    row.writeInt32LE(amount, 2 + name.length);
    return row;
  });
  return Buffer.concat([header, ...rows]);
};

const makeViewer = async (dir: string, rowCount: number) => {
  state.userData = dir;
  state.schemaPath = path.join(dir, "schema_wh3.json.zst");
  // Rust finds the schema file by itself.
  vi.stubEnv("WHMM_SCHEMA_DIR", dir);
  const source = path.join(dir, "viewer.pack");
  await fs.writeFile(
    state.schemaPath,
    Buffer.from(
      await compress(
        Buffer.from(
          JSON.stringify({
            definitions: { [table.dbName]: [schema] },
          }),
        ),
      ),
    ),
  );
  await writeRawPack(
    source,
    [
      { name: tablePath, buffer: dbTableBytes(rowCount, 6) },
      { name: textPath, buffer: Buffer.from("original\n") },
    ],
    {
      game: "wh3",
      byteMask: 3,
      refFileCount: 0,
      headerBuffer: Buffer.from([255, 255, 255, 127]),
      dependencies: [],
    },
  );

  const { default: appData } = await import("../../src/appData");
  const { DBNameToDBVersions } = await import("../../src/schema");
  DBNameToDBVersions.wh3[table.dbName] = [schema];
  const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
  asWritable(appData).currentGame = "wh3";
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: dir,
    dataFolder: dir,
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  };
  await syncRustAppState(dir);
  const main = new Proxy(
    { webContents: state.webContents, isDestroyed: () => false },
    {
      get: (target, key) => Reflect.get(target, key) ?? (() => undefined),
    },
  );
  registerIpcMainListeners(main as never, false);
  const api = await openPreload();
  const nextView = () => {
    const deliver = new Promise<PackViewData>((resolve) => api.setPacksData((_event, [view]) => resolve(view)));
    api.getPackData(source, table);
    return deliver;
  };
  return { api, source, nextView };
};

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  vi.resetModules();
  for (const map of [state.handlers, state.listeners, state.rendererListeners, state.sent]) map.clear();
});

describe("viewer pack preload", () => {
  it("accepts retained object events and restores the native table preamble and parse status", async () => {
    const api = await openPreload();
    const legacy = { packName: "old.pack", packPath: "old.pack", tables: [], packedFiles: {} };
    const native = {
      packName: "new.pack",
      packPath: "new.pack",
      tables: [tablePath],
      packedFiles: {
        [tablePath]: {
          name: tablePath,
          file_size: 5,
          start_pos: 32,
          dbPreamble: [1],
          readOnly: true,
          parseError: "Truncated row",
        },
      },
    };
    const listener = vi.fn();
    api.setPacksData(listener);
    state.webContents.send("setPacksData", [legacy, JSON.stringify(native)]);
    expect(listener).toHaveBeenCalledWith({}, [
      legacy,
      { ...native, packedFiles: { [tablePath]: { ...native.packedFiles[tablePath], dbPreamble: Buffer.from([1]) } } },
    ]);
    state.handlers.set("reloadPackForViewer", () => ({ success: true, packData: JSON.stringify(native) }));
    const reloaded = await api.reloadPackForViewer("new.pack");
    expect(reloaded.packData?.packedFiles[tablePath].dbPreamble).toEqual(Buffer.from([1]));
  });
});

describe.skipIf(!getNativeBinding())("viewer pack commands through Electron IPC", () => {
  it(
    "queries vanilla viewer tree/search through the indexed Rust reader and returns empty results on an identity miss",
    { timeout: 30_000 },
    async () => {
      const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-vanilla-viewer-index-"));
      try {
        state.userData = dir;
        const { buildVanillaPackIndex, encodeVanillaPackIndex } = await import("../../src/vanillaPackIndex/format");
        const index = buildVanillaPackIndex(
          { game: "wh3", dataFolder: dir, manifestSize: 10, manifestMtimeMs: 20, packCount: 2 },
          [
            {
              packName: "db.pack",
              fileNames: [
                "assets\\raw.bin",
                "db\\viewer_ipc_tables\\data",
                "unusedtables\\viewer_ipc_tables\\spare",
                "loose.loc",
                "text\\db\\sample.loc",
              ],
            },
            { packName: "viewer.pack", fileNames: [textPath] },
          ],
        );
        const cachePath = path.join(dir, "vanilla-pack-index-wh3.bin");
        await fs.writeFile(cachePath, Buffer.from(await compress(encodeVanillaPackIndex(index), 1)));
        vi.doMock("../../src/vanillaPackIndex/main", async (importOriginal) => ({
          ...(await importOriginal<typeof import("../../src/vanillaPackIndex/main")>()),
          resolveMainVanillaPackIndex: async () => ({
            arg: { identity: index.identity, path: cachePath },
            confirmation: 1,
          }),
        }));
        const { api } = await makeViewer(dir, 1);
        const dbPackPath = path.join(dir, "db.pack");
        const tree = await api.getVanillaPackFileTree(dbPackPath, "");
        expect(tree).toEqual({
          success: true,
          children: [
            { path: "assets", isBranch: true },
            { path: "loose.loc", isBranch: false },
            { path: "script", isBranch: true },
          ],
        });
        expect(await api.searchVanillaPackFiles(dbPackPath, "loc")).toMatchObject({
          success: true,
          filePaths: ["loose.loc"],
          truncated: false,
        });

        expect(await api.readFileFromPack(dbPackPath, textPath)).toMatchObject({ success: true, text: "original\n" });

        const { createMainCommands } = await import("../../src/backend/main");
        await createMainCommands().vanillaCacheClose({ path: cachePath });
        const stale = buildVanillaPackIndex(
          { game: "wh3", dataFolder: dir, manifestSize: 11, manifestMtimeMs: 20, packCount: 1 },
          [{ packName: "db.pack", fileNames: ["assets\\raw.bin"] }],
        );
        await fs.writeFile(cachePath, Buffer.from(await compress(encodeVanillaPackIndex(stale), 1)));
        expect(await api.getVanillaPackFileTree(dbPackPath, "")).toEqual({ success: true, children: [] });
        expect(await api.searchVanillaPackFiles(dbPackPath, "loc")).toEqual({
          success: true,
          filePaths: [],
          folderPaths: [],
          truncated: false,
        });
      } finally {
        vi.doUnmock("../../src/vanillaPackIndex/main");
        const { getMainBackend } = await import("../../src/backend/main");
        getMainBackend().releaseMemory?.();
        await fs.rm(dir, { recursive: true, force: true });
      }
    },
  );

  it(
    "exports selected DB/LOC and raw files from the native reader with staged values taking precedence",
    { timeout: 30_000 },
    async () => {
      const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-viewer-export-"));
      try {
        const { api, source, nextView } = await makeViewer(dir, 1);
        const exportSchema: DBVersion = {
          version: 0,
          fields: [
            keyField,
            { ...keyField, name: "optional", field_type: "OptionalStringU8", is_key: false },
            { ...keyField, name: "value", field_type: "F32", is_key: false },
          ],
        };
        const { DBNameToDBVersions } = await import("../../src/schema");
        DBNameToDBVersions.wh3[table.dbName] = [exportSchema];
        const locPath = "text\\db\\mod.loc";
        const rawPath = "script\\disk.bin";
        const stagedRawPath = "script\\staged.lua";
        const locBytes = serializePackFileDataToBuffer({
          name: locPath,
          tableSchema: LocVersion,
          schemaFields: [
            { type: "StringU16", fields: [{ type: "String", val: "greeting" }] },
            { type: "StringU16", fields: [{ type: "String", val: "Hello" }] },
            { type: "Boolean", fields: [{ type: "Int8", val: 0 }] },
          ],
        });
        const rows: Field[][][] = [
          [
            [
              { type: "Int16", val: 5 },
              { type: "String", val: "row_0" },
            ],
            [
              { type: "Int8", val: 1 },
              { type: "Int16", val: 0 },
              { type: "String", val: "" },
            ],
            [{ type: "F32", val: 0.1 }],
          ],
        ];
        const specialPath = "db\\viewer_ipc_special_tables\\data";
        const specialTable = "viewer_ipc_special_tables";
        DBNameToDBVersions.wh3[specialTable] = [exportSchema];
        await fs.writeFile(
          state.schemaPath,
          Buffer.from(
            await compress(
              Buffer.from(
                JSON.stringify({
                  definitions: { [table.dbName]: [exportSchema], [specialTable]: [exportSchema] },
                }),
              ),
            ),
          ),
        );
        const specialRows: Field[][][] = [
          [
            [
              { type: "Int16", val: 5 },
              { type: "String", val: "special_inf" },
            ],
            [{ type: "Int8", val: 0 }],
            [{ type: "F32", val: Number.POSITIVE_INFINITY }],
          ],
          [
            [
              { type: "Int16", val: 5 },
              { type: "String", val: "special_optional" },
            ],
            [{ type: "Int8", val: 2 }],
            [{ type: "F32", val: 1.5 }],
          ],
        ];
        await writeRawPack(
          source,
          [
            { name: tablePath, buffer: serializeDbTable(exportSchema, rows, { version: 0 }) },
            { name: specialPath, buffer: serializeDbTable(exportSchema, specialRows, { version: 0 }) },
            { name: locPath, buffer: locBytes },
            { name: rawPath, buffer: Buffer.from([0, 255, 1, 2]) },
            { name: "..\\escape.bin", buffer: Buffer.from("invalid path") },
            { name: "db\\viewer_ipc_tables\\broken", buffer: Buffer.from("not a table") },
          ],
          {
            game: "wh3",
            byteMask: 3,
            refFileCount: 0,
            headerBuffer: Buffer.from([255, 255, 255, 127]),
            dependencies: [],
          },
        );

        const view = await nextView();
        const edited = view.packedFiles[tablePath];
        edited.schemaFields![2].fields[0].val = 0.25;
        expect(await api.saveDBTableEdits(source, edited)).toMatchObject({ success: true });
        await api.saveTextPackedFileEdits(source, stagedRawPath, "staged payload");
        const output = path.join(dir, "exported");
        const result = await api.exportPackedFilesToDirectory(source, output, [
          tablePath,
          specialPath,
          locPath,
          rawPath,
          stagedRawPath,
          "db\\viewer_ipc_tables\\broken",
          "missing\\absent.bin",
          "..\\escape.bin",
        ]);
        expect(result.success).toBe(true);
        expect(result.writtenCount).toBe(5);
        expect(result.skipped).toEqual(
          expect.arrayContaining([
            { name: "db\\viewer_ipc_tables\\broken", reason: "No matching parsed table schema" },
            { name: "missing\\absent.bin", reason: "File was not found in the pack" },
            { name: "..\\escape.bin", reason: "Invalid output path" },
          ]),
        );
        const dbTsv = await fs.readFile(path.join(output, "db", "viewer_ipc_tables", "data.tsv"), "utf8");
        expect(dbTsv).toContain("0.250");
        expect(dbTsv).toContain("\t\t0.250"); // present empty OptionalStringU8 remains distinct from the absent value.
        const specialTsv = await fs.readFile(path.join(output, "db", "viewer_ipc_special_tables", "data.tsv"), "utf8");
        expect(specialTsv).toContain("Infinity");
        expect(specialTsv).toContain("\t2\t1.500");
        expect(await fs.readFile(path.join(output, "text", "db", "mod.loc.tsv"), "utf8")).toContain("Hello");
        expect(await fs.readFile(path.join(output, "script", "disk.bin"))).toEqual(Buffer.from([0, 255, 1, 2]));
        expect(await fs.readFile(path.join(output, "script", "staged.lua"), "utf8")).toBe("staged payload");

        const memorySource = "memory://viewer-export-source";
        await api.saveTextPackedFileEdits(memorySource, stagedRawPath, "memory overlay");
        const memoryOutput = path.join(dir, "memory-export");
        expect(await api.exportPackedFilesToDirectory(memorySource, memoryOutput, [stagedRawPath])).toMatchObject({
          success: true,
          writtenCount: 1,
        });
        expect(await fs.readFile(path.join(memoryOutput, "script", "staged.lua"), "utf8")).toBe("memory overlay");

        const blocker = path.join(dir, "not-a-directory");
        await fs.writeFile(blocker, "file");
        const failedWrite = await api.exportPackedFilesToDirectory(source, blocker, [rawPath]);
        expect(failedWrite.success).toBe(false);
        expect(failedWrite.error).toContain(rawPath);
      } finally {
        const { getMainBackend } = await import("../../src/backend/main");
        getMainBackend().releaseMemory?.();
        await fs.rm(dir, { recursive: true, force: true });
      }
    },
  );

  it(
    "creates an empty pack and commits or overwrites one flow without clearing unrelated staging",
    { timeout: 30_000 },
    async () => {
      const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-viewer-flow-write-"));
      try {
        const { api } = await makeViewer(dir, 1);
        const created = await api.createNewPack("created", dir);
        expect(created).toMatchObject({ success: true });
        const packPath = created.packPath!;
        expect(await api.getPackFilesList(packPath)).toEqual([]);
        await api.saveTextPackedFileEdits(packPath, textPath, "pending");
        expect(await api.saveFlowToPack(packPath, "example", "first")).toMatchObject({
          success: true,
          flowName: "whmmflows\\example.json",
        });
        expect(await api.saveFlowToPack(packPath, "EXAMPLE", "collision")).toMatchObject({
          success: false,
          alreadyExists: true,
          packPath,
          flowName: "whmmflows\\example.json",
        });
        expect(await api.saveFlowToPack(packPath, "example", "updated", true)).toMatchObject({ success: true });
        const { createMainCommands } = await import("../../src/backend/main");
        expect((await createMainCommands().packStaging({ path: packPath })).upserts.map(({ name }) => name)).toEqual([
          textPath,
        ]);
        expect(await api.readFileFromPack(packPath, "whmmflows\\example.json")).toMatchObject({
          success: true,
          text: "updated",
        });
      } finally {
        const { getMainBackend } = await import("../../src/backend/main");
        getMainBackend().releaseMemory?.();
        await fs.rm(dir, { recursive: true, force: true });
      }
    },
  );

  it(
    "clones rows and localization to memory and disk and detects vanilla key collisions",
    { timeout: 60_000 },
    async () => {
      const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-db-clone-execute-ipc-"));
      try {
        const { api, source } = await makeViewer(dir, 2);
        const { createMainCommands } = await import("../../src/backend/main");
        // The clone reads the schema file only: the references are in the file, and `names_tables.id` is one of the
        // game's numeric-ID columns.
        const cloneTable = { dbName: "names_tables" };
        const clonePath = "db\\names_tables\\data";
        const cloneSchema: DBVersion = {
          ...schema,
          fields: [
            keyField,
            { ...keyField, name: "id", field_type: "I32", is_key: false },
            { ...keyField, name: "exact", field_type: "I64", is_key: false },
            { ...keyField, name: "linked", is_key: false, is_reference: ["names", "key"] },
          ],
          localised_fields: ["label", "blank"].map((name) => ({ ...keyField, name })),
          localised_key_order: [0],
        };
        await fs.writeFile(
          state.schemaPath,
          await compress(Buffer.from(JSON.stringify({ definitions: { [cloneTable.dbName]: [cloneSchema] } }))),
        );
        const metadata = {
          game: "wh3" as const,
          byteMask: 3,
          refFileCount: 0,
          headerBuffer: Buffer.from([255, 255, 255, 127]),
          dependencies: [],
        };
        const exact = "9007199254740993";
        const dbBytes = (...rows: [string, number][]) =>
          serializeDbTable(
            cloneSchema,
            rows.map(([key, val]) => [
              [
                { type: "Int16", val: Buffer.byteLength(key) },
                { type: "String", val: key },
              ],
              [{ type: "I32", val }],
              [{ type: "I64", val: exact }],
              [
                { type: "Int16", val: Buffer.byteLength(key) },
                { type: "String", val: key },
              ],
            ]),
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
        const sourceLoc = "text\\db\\source.loc";
        const labelKey = "names_label_row_0";
        const blankKey = "names_blank_row_0";
        const modSurrogateKey = "names_\ud800";
        const vanillaSurrogatePairKey = "names_😀";
        await writeRawPack(
          source,
          [
            { name: clonePath, buffer: dbBytes(["row_0", 6], ["row_1", 6]) },
            {
              name: sourceLoc,
              buffer: locBytes(sourceLoc, [blankKey, "Earlier"], [blankKey, ""], [modSurrogateKey, "Mod \ud800"]),
            },
          ],
          metadata,
        );
        await writeRawPack(
          path.join(dir, "db.pack"),
          [{ name: clonePath, buffer: dbBytes(["vanilla_taken", 42], ["row_0", 420]) }],
          metadata,
        );
        const originalLabel = "Original label é";
        const vanillaPath = path.join(dir, "local_en.pack");
        await writeRawPack(
          vanillaPath,
          [
            {
              name: sourceLoc,
              buffer: locBytes(
                sourceLoc,
                [labelKey, originalLabel],
                [blankKey, "Vanilla text"],
                [vanillaSurrogatePairKey, "Vanilla UTF-16 key"],
              ),
            },
          ],
          metadata,
        );

        const node: IViewerTreeNodeWithData = {
          name: `${cloneTable.dbName} key : row_0`,
          children: [],
          tableName: cloneTable.dbName,
          columnName: "key",
          value: "row_0",
        };
        const root: IViewerTreeNodeWithData = {
          name: "key",
          children: [node],
          tableName: "",
          columnName: "",
          value: "",
        };
        const clone = (newKey: string, destination: DBCloneSaveOptions["destination"]) =>
          api.executeDBDuplication(source, [node.name], { [node.name]: node }, { [node.name]: newKey }, {}, root, {
            destination,
            isAppendSave: false,
            savePackedFileName: "cloned",
            savePackFileName: "clone_result",
          });
        expect(await clone("vanilla_taken", "memory")).toMatchObject({
          ok: false,
          error: `Key collision: ${cloneTable.dbName}.key already contains 'vanilla_taken'`,
        });
        const memory = await clone("renamed", "memory");
        const outputDb = `db\\${cloneTable.dbName}\\cloned`;
        const outputLoc = "text\\db\\cloned.loc";
        const renamedLoc = "names_label_renamed";
        const renamedBlank = "names_blank_renamed";
        expect(memory).toMatchObject({ ok: true });
        const expectNewId = (value: number) => {
          expect(Number.isInteger(value)).toBe(true);
          expect(value).toBeGreaterThanOrEqual(0);
          expect(value).toBeLessThan(2 ** 31 - 1);
          expect([6, 42, 420]).not.toContain(value);
        };
        const memoryRows = memory.generatedPackedFiles?.find(({ name }) => name === outputDb)
          ?.schemaFields as AmendedSchemaField[];
        const memoryId = memoryRows[1].resolvedKeyValue;
        expectNewId(Number(memoryId));
        expect(
          memory.generatedPackedFiles?.map(({ name, schemaFields }) => ({
            name,
            values: (schemaFields as AmendedSchemaField[]).map((cell) => cell.resolvedKeyValue),
          })),
        ).toEqual([
          { name: outputDb, values: ["renamed", memoryId, "9007199254740992", "renamed"] },
          { name: outputLoc, values: [renamedLoc, originalLabel, "false", renamedBlank, "", "false"] },
        ]);
        const expectedLocBytes = locBytes(outputLoc, [renamedLoc, originalLabel], [renamedBlank, ""]);
        const memoryLoc = memory.generatedPackedFiles!.find(({ name }) => name === outputLoc)!;
        expect(memoryLoc.file_size).toBe(expectedLocBytes.length);
        expect(serializePackFileDataToBuffer(memoryLoc)).toEqual(expectedLocBytes);

        const destination = path.join(dir, "clone_result.pack");
        expect(await clone("renamed", "pack")).toMatchObject({ ok: true, outputPackPath: destination });
        const commands = createMainCommands();
        const readOutput = (fileName: string) =>
          commands.packReadFile({ path: destination, game: "wh3", fileName, wantBytes: true });
        const savedDb = await readOutput(outputDb);
        expect(savedDb).toMatchObject({ found: true });
        const savedBytes = Buffer.from(savedDb.bytesBase64!, "base64");
        const savedId = savedBytes.readInt32LE(5 + 2 + Buffer.byteLength("renamed"));
        expectNewId(savedId);
        expect(savedBytes).toEqual(dbBytes(["renamed", savedId]));
        expect(await readOutput(outputLoc)).toMatchObject({
          found: true,
          bytesBase64: expectedLocBytes.toString("base64"),
        });
      } finally {
        const { getMainBackend } = await import("../../src/backend/main");
        getMainBackend().releaseMemory?.();
        await fs.rm(dir, { recursive: true, force: true });
      }
    },
  );

  it(
    "builds a DB Clone tree from the first matching file and preserves its canonical descendants",
    { timeout: 30_000 },
    async () => {
      const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-db-clone-tree-ipc-"));
      try {
        const { api, source } = await makeViewer(dir, 1);
        const rootTable = "clone_tree_roots_tables";
        const linkTable = "clone_tree_links_tables";
        const leafTable = "clone_tree_leaves_tables";
        const reference = (name: string, tableName: string): DBField => ({
          ...keyField,
          name,
          is_key: false,
          is_reference: [tableName.slice(0, -"_tables".length), "key"],
        });
        const definitions: Record<string, DBVersion[]> = {
          [rootTable]: [{ version: 0, fields: [keyField, reference("link", linkTable)] }],
          [linkTable]: [{ version: 0, fields: [keyField, reference("leaf", leafTable)] }],
          [leafTable]: [{ version: 0, fields: [keyField, reference("root", rootTable)] }],
        };
        const packed = (tableName: string, fileName: string, rows: string[][]) => {
          const stringCell = (val: string): Field[] => [
            { type: "Int16", val: Buffer.byteLength(val) },
            { type: "String", val },
          ];
          return {
            name: `db\\${tableName}\\${fileName}`,
            buffer: serializeDbTable(
              definitions[tableName][0],
              rows.map((row) => row.map(stringCell)),
            ),
          };
        };
        await fs.writeFile(state.schemaPath, await compress(Buffer.from(JSON.stringify({ definitions }))));
        const metadata = {
          game: "wh3" as const,
          byteMask: 3,
          refFileCount: 0,
          headerBuffer: Buffer.from([255, 255, 255, 127]),
          dependencies: [],
        };
        await writeRawPack(
          source,
          [
            packed(linkTable, "z_duplicate", [["link_1", "skipped"]]),
            packed(rootTable, "rows", [
              ["start", "link_1"],
              ["sibling", ""],
            ]),
            packed(leafTable, "rows", [
              ["leaf_1", "start"],
              ["leaf_1", "sibling"],
              ["leaf_2", "start"],
              ["skipped", "start"],
            ]),
            packed(linkTable, "a_first", [
              ["link_1", "leaf_1"],
              ["link_1", "leaf_2"],
            ]),
          ],
          metadata,
        );
        await writeRawPack(path.join(dir, "db.pack"), [], metadata);
        // The clone reads the schema file written above; the reference maps of the renderer are not involved.
        const node = (
          tableName: string,
          value: string,
          children: IViewerTreeNodeWithData[] = [],
        ): IViewerTreeNodeWithData => ({
          tableName,
          columnName: "key",
          value,
          name: `${tableName} key : ${value}`,
          children,
        });
        const indirectNode = (tableName: string, value: string): IViewerTreeNodeWithData => ({
          ...node(tableName, value),
          isIndirectRef: true,
        });
        const firstLeaf = node(leafTable, "leaf_1", [node(rootTable, "sibling")]);

        const tree = await api.buildDBReferenceTree(
          source,
          { dbName: rootTable, dbSubname: "rows", packPath: source },
          { row: 0, col: 0 },
          [],
          [],
        );
        expect(tree).toEqual({
          name: "key",
          tableName: "",
          columnName: "",
          value: "",
          // The leaf row that only the shadowed link file reaches is an indirect reference of the root: a leaf row
          // names it in `root`.
          children: [
            node(rootTable, "start", [
              node(linkTable, "link_1", [firstLeaf, node(leafTable, "leaf_2")]),
              indirectNode(leafTable, "skipped"),
            ]),
          ],
        });

        const expanded = await api.buildDBReferenceTree(
          source,
          { dbName: rootTable, dbSubname: "rows", packPath: source },
          { row: -1, col: -1 },
          [[leafTable, "key", "skipped"]],
          [node(rootTable, "start")],
        );
        expect(expanded).toEqual({
          name: "key",
          tableName: "",
          columnName: "",
          value: "",
          // `link_1` names `leaf_1` in its `leaf` column, so it is an indirect reference of that leaf.
          children: [
            node(rootTable, "start", [
              {
                ...firstLeaf,
                children: [...firstLeaf.children, indirectNode(linkTable, "link_1")],
              },
              indirectNode(leafTable, "leaf_2"),
            ]),
          ],
        });
      } finally {
        const { getMainBackend } = await import("../../src/backend/main");
        getMainBackend().releaseMemory?.();
        await fs.rm(dir, { recursive: true, force: true });
      }
    },
  );

  it(
    "reads native JSON, stages through Rust, then updates the viewer and disk on save",
    { timeout: 30_000 },
    async () => {
      const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-viewer-ipc-"));
      try {
        const { api, source, nextView } = await makeViewer(dir, 2);
        const { createMainCommands } = await import("../../src/backend/main");
        const view = await nextView();
        expect(typeof (state.sent.get("setPacksData")?.[0] as unknown[])[0]).toBe("string");
        expect(view.packedFiles[tablePath].schemaFields?.[1].fields[0].val).toBe(6);
        expect(await api.getPackFilesList(source)).toEqual([tablePath, textPath]);

        const edited = view.packedFiles[tablePath];
        edited.schemaFields![1].fields[0].val = 17;
        expect(await api.saveDBTableEdits(source, edited)).toMatchObject({ success: true });
        expect(await api.saveTextPackedFileEdits(source, textPath, "updated\n")).toMatchObject({ success: true });
        expect((await createMainCommands().packStaging({ path: source })).upserts.map(({ name }) => name)).toEqual([
          tablePath,
          textPath,
        ]);
        expect(await api.readFileFromPack(source, textPath)).toMatchObject({ success: true, text: "updated\n" });
        expect((await api.getPackRowsForSave(source, [table.dbName], false)).rowsByTable[table.dbName]).toEqual([
          { key: "row_0", amount: "17" },
          { key: "row_1", amount: "6" },
        ]);
        expect(await api.savePackWithUnsavedFiles(source)).toMatchObject({ success: true, replacedOriginal: true });
        expect(await createMainCommands().packStaging({ path: source })).toEqual({ upserts: [], deleted: [] });
        expect(state.sent.has("applySavedPackData")).toBe(true);
        expect((await nextView()).packedFiles[tablePath].schemaFields?.[1].fields[0].val).toBe(17);

        // The clone reads the schema file: the parent table's `id` is referenced by `amount`, and its `child` column
        // references the clone table's key (so `key` is what a reverse lookup returns).
        const parentTable = "viewer_ipc_parent_tables";
        await fs.writeFile(
          state.schemaPath,
          await compress(
            Buffer.from(
              JSON.stringify({
                definitions: {
                  [table.dbName]: [
                    {
                      ...schema,
                      fields: [keyField, { ...schema.fields[1], is_reference: ["viewer_ipc_parent", "id"] }],
                    },
                  ],
                  [parentTable]: [
                    {
                      version: 0,
                      fields: [
                        { ...keyField, name: "id" },
                        { ...keyField, name: "child", is_key: false, is_reference: ["viewer_ipc", "key"] },
                      ],
                    },
                  ],
                },
              }),
            ),
          ),
        );
        const selected = {
          name: `${parentTable} id : 17`,
          children: [],
          tableName: parentTable,
          columnName: "id",
          value: "17",
        };
        expect(await api.buildDBIndirectReferences(source, selected, [])).toEqual([
          {
            name: `${table.dbName} key : row_0`,
            children: [],
            tableName: table.dbName,
            columnName: "key",
            value: "row_0",
            isIndirectRef: true,
          },
        ]);
        expect(await api.buildDBIndirectReferences(source, selected, [[table.dbName, "key", "row_0"]])).toEqual([]);

        const renamed = "script\\renamed.lua";
        expect(await api.renamePackedFilesInPack(source, [{ originalPath: textPath, newPath: renamed }])).toMatchObject(
          {
            success: true,
          },
        );
        expect(await api.readFileFromPack(source, textPath)).toMatchObject({ success: false });
        expect(await api.readFileFromPack(source, renamed)).toMatchObject({ success: true, text: "updated\n" });
        const copy = path.join(dir, "copy.pack");
        await fs.copyFile(source, copy);
        const originalCopy = await fs.readFile(copy);
        expect(await api.savePackAsWithUnsavedFiles(source, "copy", dir)).toMatchObject({
          success: false,
          alreadyExists: true,
          savedPath: copy,
        });
        expect(await fs.readFile(copy)).toEqual(originalCopy);
        expect(await api.savePackAsWithUnsavedFiles(source, "copy", dir, true)).toMatchObject({
          success: true,
          savedPath: copy,
        });
        expect(await api.readFileFromPack(copy, renamed)).toMatchObject({ success: true, text: "updated\n" });
        expect(await api.readFileFromPack(source, textPath)).toMatchObject({ success: true, text: "updated\n" });

        const memorySource = "memory://viewer-ipc-copy-source";
        expect(await api.saveTextPackedFileEdits(memorySource, textPath, "snapshot\n")).toMatchObject({
          success: true,
        });
        await createMainCommands().packStage({
          path: memorySource,
          game: "wh3",
          operations: [{ kind: "upsertText", name: textPath, text: "native overlay\n" }],
        });
        expect(await api.copyPackedFileToPack(memorySource, textPath, copy)).toMatchObject({ success: true });
        expect(await api.savePackWithUnsavedFiles(copy)).toMatchObject({ success: true });
        expect(await api.readFileFromPack(copy, textPath)).toMatchObject({ success: true, text: "native overlay\n" });

        expect(await api.saveTextPackedFileEdits(source, textPath, "pending text\n")).toMatchObject({ success: true });
        expect(await api.saveNodeFlow("example", '{"nodes":[]}', source)).toMatchObject({ success: true });
        expect((await createMainCommands().packStaging({ path: source })).upserts).toHaveLength(2);
        await expect(
          createMainCommands().packStage({
            path: source,
            game: "wh3",
            rebaseSource: true,
            operations: [],
          }),
        ).rejects.toMatchObject({ code: "INVALID_ARGS" });
        const immediate = await api.saveFlowToPack(source, "example", '{"nodes":[]}', true);
        expect(immediate).toMatchObject({ success: true });
        expect((await createMainCommands().packStaging({ path: source })).upserts.map(({ name }) => name)).toEqual([
          textPath,
        ]);
        expect(await api.savePackWithUnsavedFiles(source)).toMatchObject({ success: true });
        expect(await api.readFileFromPack(source, textPath)).toMatchObject({ success: true, text: "pending text\n" });
        expect(await api.saveTextPackedFileEdits(source, textPath, "discard me\n")).toMatchObject({ success: true });
        const reloaded = await api.reloadPackForViewer(source);
        expect(reloaded).toMatchObject({ success: true, packData: { packPath: source } });
        expect(await createMainCommands().packStaging({ path: source })).toEqual({ upserts: [], deleted: [] });
        expect(await api.readFileFromPack(source, textPath)).toMatchObject({ success: true, text: "pending text\n" });

        expect(await api.saveTextPackedFileEdits(source, textPath, "keep pending\n")).toMatchObject({ success: true });
        await fs.rename(source, path.join(dir, "moved.pack"));
        expect(await api.reloadPackForViewer(source)).toMatchObject({ success: false });
        expect((await createMainCommands().packStaging({ path: source })).upserts.map(({ name }) => name)).toEqual([
          textPath,
        ]);
      } finally {
        const { getMainBackend } = await import("../../src/backend/main");
        getMainBackend().releaseMemory?.();
        await fs.rm(dir, { recursive: true, force: true });
      }
    },
  );

  const env = process.env;
  it.skipIf(env.WHMM_BENCH !== "1")(
    "measures a repeated table view against the retained TypeScript view",
    {
      timeout: 30_000,
    },
    async () => {
      const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-viewer-ipc-bench-"));
      try {
        const rowCount = 20_000;
        const { source, nextView } = await makeViewer(dir, rowCount);
        const { readPack, getPackViewData } = await import("../../src/packFileSerializer");
        const parsed = await readPack(source, { tablesToRead: [tablePath], skipVanillaIndexCache: true });
        const retained = getPackViewData(parsed, table);
        expect(retained?.packedFiles[tablePath].schemaFields).toHaveLength(rowCount * schema.fields.length);
        expect((await nextView()).packedFiles[tablePath].schemaFields).toHaveLength(rowCount * schema.fields.length);

        const legacy: number[] = [];
        const native: number[] = [];
        for (let run = 0; run < 5; run++) {
          await new Promise<void>((resolve) => setImmediate(resolve));
          const legacyStart = performance.now();
          state.webContents.send("setPacksData", [retained]);
          legacy.push(performance.now() - legacyStart);
          const nativeStart = performance.now();
          await nextView();
          native.push(performance.now() - nativeStart);
        }
        const median = (times: number[]) => [...times].sort((a, b) => a - b)[2].toFixed(1);
        console.info(
          "Repeated viewer request with %d rows and V8 IPC serialization: retained TS %s ms, Rust %s ms (medians).",
          rowCount,
          median(legacy),
          median(native),
        );
      } finally {
        const { getMainBackend } = await import("../../src/backend/main");
        getMainBackend().releaseMemory?.();
        await fs.rm(dir, { recursive: true, force: true });
      }
    },
  );
});
