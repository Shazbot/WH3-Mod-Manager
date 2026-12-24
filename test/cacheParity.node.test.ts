import * as fs from "node:fs/promises";
import { freezeRustFiles } from "./helpers/rustGoldenInputs";
import * as fsSync from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { getNativeBinding } from "../src/native/loader";
import { readPackIndex, writeRawPack } from "../src/packCore/packFile";
import { compress, decompress } from "../src/native/zstd";
import {
  buildVanillaPackIndex,
  encodeVanillaPackIndex,
  type VanillaPackIndexIdentity,
} from "../src/vanillaPackIndex/format";
import {
  decodeVanillaPackFilesCache,
  encodeVanillaPackFilesCache,
  VANILLA_PACK_FILES_CACHE_VERSION,
  type VanillaPackFilesCache,
} from "../src/vanillaPackFilesCacheFormat";
import { buildVanillaDbCacheFromTables, buildVanillaLocCacheBytes } from "./helpers/tsVanillaCacheBuilders";
import { dumpRustDb, dumpRustLoc, dumpTsDb, dumpTsLoc } from "./helpers/vanillaCacheParity";
import type { DBVersion, Field } from "../src/packFileTypes";
import { assertOrRegenerateGolden, verifyFixtureManifest } from "./helpers/cacheParity/manifest";
import { acceptedDifferences } from "./helpers/cacheParity/acceptedDifferences";
import {
  commands,
  dumpRustFilesCache,
  dumpRustIndex,
  dumpTsFilesCache,
  dumpTsIndex,
  type IndexProbes,
} from "./helpers/vanillaPackCacheParity";
import wvfcInput from "./fixtures/cacheParity/wvfc/records/input.json";
import wdbcInput from "./fixtures/cacheParity/wdbc/synthetic/input.json";
import wdbcStoreInput from "./fixtures/cacheParity/wdbc/store/input.json";
import wlccInput from "./fixtures/cacheParity/wlcc/ordered-overrides/input.json";
import pathMemoInput from "./fixtures/cacheParity/wvpi/path-memo/input.json";
import { metadata, i32, versionBlock } from "./helpers/vanillaCacheSynthetic";
import { asWritable } from "./helpers/writableAppData";

const electronState = vi.hoisted(() => ({ userData: "" }));
vi.mock("electron", () => ({ app: { getPath: () => electronState.userData } }));

const binding = getNativeBinding();
const addonEnabled = process.env.WHMM_NATIVE !== "off";
let temporaryDirectory = "";

afterEach(async () => {
  if (temporaryDirectory) await fs.rm(temporaryDirectory, { recursive: true, force: true });
  temporaryDirectory = "";
});

beforeEach(() => {
  verifyFixtureManifest(path.join(process.cwd(), "test/fixtures/cacheParity/manifest.json"));
});

// the TypeScript-written caches and how to read them, for the Rust replay
const frozenFiles: Record<string, Uint8Array> = {};
const frozenReads: Record<string, Record<string, unknown>> = {};

const makeTemp = async () => {
  temporaryDirectory = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-cache-parity-"));
  return temporaryDirectory;
};

const confirmNativeCommand = async (command: string) => {
  expect(binding).toBeTruthy();
  const status = await commands().nativeStatus({});
  expect(status.commands).toContain(command);
};

describe("S9 cache reader parity fixtures", () => {
  it("registers the accepted differences exercised by cache fixtures", () => {
    expect(new Set(acceptedDifferences.map(({ id }) => id)).size).toBe(acceptedDifferences.length);
    expect(acceptedDifferences.map(({ id }) => id)).toEqual(
      expect.arrayContaining([
        "D-CACHE-BYTES",
        "D-DEFAULT-VERSIONS-RACE",
        "D-COMPAT-STAT",
        "D-CUSTOMIZABLE-CACHE",
      ]),
    );
    expect(acceptedDifferences.flatMap(({ fixtures }) => fixtures)).toEqual(
      expect.arrayContaining([
        "wdbc/synthetic",
        "wlcc/ordered-overrides",
        "wvpi/store-build",
        "wvfc/records",
        "default-versions/race",
        "headers/cache-startup",
        "customizable/tables-list-change",
        "customizable/empty-hit",
        "customizable/vanished-mod",
      ]),
    );
  });

  it("pins TS WVPI output and the Rust reader accepts that same file", async () => {
    const root = await makeTemp();
    const identity: VanillaPackIndexIdentity = {
      game: "wh3",
      dataFolder: "<TMP>",
      manifestSize: 17,
      manifestMtimeMs: 1_700_000_000_123.5,
      packCount: 3,
    };
    const index = buildVanillaPackIndex(identity, [
      { packName: "first.pack", fileNames: ["DB\\astral_😀.bin", "DB/a.bin", "shared.bin"] },
      { packName: "later.pack", fileNames: ["db/shared.bin", "db/a.bin", "db/￿.bin"] },
      { packName: "empty.pack", fileNames: [] },
    ]);
    const raw = encodeVanillaPackIndex(index);
    const file = path.join(root, "vanilla-pack-index-wh3.bin");
    await fs.writeFile(file, addonEnabled ? await compress(raw, 1) : raw);
    const probes: IndexProbes = {
      files: ["db/a.bin", "DB\\SHARED.BIN", "db\\nothing", "db\\astral_😀.bin"],
      prefixes: ["", "db", "db\\"],
      trees: [{ prefix: "db", offset: 0, limit: 50 }],
      searches: [{ query: "bin", maxResults: 50 }],
      matchings: [{ suffixes: [".bin"] }],
    };
    // uncompressed: the Rust replay compresses it
    frozenFiles["wvpi.raw"] = raw;
    frozenReads.wvpi = { identity, probes };
    const ts = await dumpTsIndex(raw, probes, identity);
    expect(ts.status).toBe("ready");
    expect(ts.summary).toMatchObject({
      fileCount: 5,
      packNames: ["first.pack", "later.pack", "empty.pack"],
      identity,
    });
    expect(ts.find).toEqual(["later.pack", "later.pack", null, "first.pack"]);
    if (!addonEnabled) {
      console.info("Skipping Rust WVPI reader because WHMM_NATIVE=off; TS fixture/reference was checked.");
      return;
    }
    const c = commands();
    await confirmNativeCommand("vanilla_pack_index_open");
    const rust = await dumpRustIndex(file, probes, identity);
    expect(rust.status).toBe("ready");
    expect(rust).toEqual(ts);
    const stale = { ...identity, manifestSize: identity.manifestSize + 1 };
    expect((await c.vanillaPackIndexOpen({ path: file, identity: stale })).status).toBe("miss");
  });

  it("pins TS WVFC records, including ordered files and legacy names-only entries", async () => {
    const root = await makeTemp();
    const cache: VanillaPackFilesCache = {
      version: VANILLA_PACK_FILES_CACHE_VERSION,
      entries: Object.fromEntries(
        wvfcInput.records.map(({ relativePath, packHeader, ...entry }) => [
          path.resolve(root, relativePath),
          {
            ...entry,
            ...(packHeader
              ? {
                  packHeader: {
                    ...packHeader,
                    header: Buffer.from(packHeader.header),
                    header_buffer: Buffer.from(packHeader.header_buffer),
                  },
                }
              : {}),
          },
        ]),
      ),
    };
    const raw = encodeVanillaPackFilesCache(cache);
    const file = path.join(root, "vanilla-pack-files-cache.bin");
    await fs.writeFile(file, addonEnabled ? await compress(raw, 1) : raw);
    const ts = dumpTsFilesCache(raw);
    expect(ts.status).toBe("ready");
    const records = ts.records ?? [];
    const expanded = records[0] as {
      kind: string;
      size: number;
      lastChangedLocal: number;
      dependencyPacks: string[];
      packedFiles: Array<{ name: string; fileSize: number; startPos: number; isCompressed: boolean }>;
    };
    const legacy = records[1] as { packedFileNames: string[] };
    assertOrRegenerateGolden(path.join(process.cwd(), "test/fixtures/cacheParity/wvfc/records/golden.json"), {
      validation: ts.validation,
      recordKinds: records.map((record) => (typeof record === "string" ? record : (record as { kind?: string }).kind)),
      expanded: {
        size: expanded.size,
        lastChangedLocal: expanded.lastChangedLocal,
        dependencyPacks: expanded.dependencyPacks,
        packedFiles: expanded.packedFiles,
      },
      legacyNames: legacy.packedFileNames,
    });
    if (!addonEnabled) {
      console.info("Skipping Rust WVFC reader because WHMM_NATIVE=off; TS fixture/reference was checked.");
      return;
    }
    await confirmNativeCommand("vanilla_pack_files_cache_open");
    const rust = await dumpRustFilesCache(file);
    expect(rust.status).toBe("ready");
    expect(rust).toEqual(ts);
  });

  it("cross-reads a Rust WVFC write and recognizes a TS-written cache as a no-write hit", async () => {
    if (!addonEnabled) return;
    const root = await makeTemp();
    const dataFolder = path.join(root, "data");
    const userData = path.join(root, "userData");
    await Promise.all([fs.mkdir(dataFolder), fs.mkdir(userData)]);
    const packA = path.join(dataFolder, "a.pack");
    const packB = path.join(dataFolder, "b.pack");
    const cachePath = path.join(userData, "vanilla-pack-files-cache.bin");
    const packEntries = [
      { name: "db\\example_tables\\entry-a", buffer: Buffer.from([1, 2, 3]) },
      { name: "db\\example_tables\\entry-b", buffer: Buffer.from([4, 5, 6]) },
    ];
    await Promise.all([
      writeRawPack(packA, [packEntries[0]!], metadata),
      writeRawPack(packB, [packEntries[1]!], metadata),
    ]);
    const { default: appData } = await import("../src/appData");
    const previousUserData = electronState.userData;
    const previousGame = appData.currentGame;
    const previousGamePaths = appData.gamesToGameFolderPaths.wh3;
    const previousVanillaNames = appData.allVanillaPackNames;
    electronState.userData = userData;
    asWritable(appData).currentGame = "wh3";
    appData.gamesToGameFolderPaths.wh3 = { ...previousGamePaths, dataFolder };
    asWritable(appData).allVanillaPackNames = new Set(["a.pack", "b.pack"]);
    const makeEntry = async (packPath: string) => {
      const stats = await fs.stat(packPath);
      const indexed = readPackIndex(packPath, { game: "wh3" });
      return {
        size: stats.size,
        lastChangedLocal: stats.mtimeMs,
        packedFiles: indexed.entries.map((entry) => ({
          name: entry.name,
          file_size: entry.file_size,
          start_pos: entry.start_pos,
          is_compressed: entry.is_compressed,
        })),
        packHeader: {
          header: Buffer.from(indexed.header.signature),
          byteMask: indexed.header.byteMask,
          refFileCount: indexed.header.refFileCount,
          pack_file_index_size: indexed.header.dependencyIndexSize,
          pack_file_count: indexed.header.fileCount,
          header_buffer: Buffer.from(indexed.header.headerBuffer),
        },
        dependencyPacks: indexed.dependencies,
      };
    };
    const entryA = await makeEntry(packA);
    const entryB = await makeEntry(packB);
    const priorCache: VanillaPackFilesCache = {
      version: VANILLA_PACK_FILES_CACHE_VERSION,
      entries: { [path.resolve(packA)]: entryA },
    };
    const expectedCache: VanillaPackFilesCache = {
      version: VANILLA_PACK_FILES_CACHE_VERSION,
      entries: { [path.resolve(packA)]: entryA, [path.resolve(packB)]: entryB },
    };
    const serializer = await import("../src/packFileSerializer");
    const priorCompressed = await compress(Buffer.from(encodeVanillaPackFilesCache(priorCache)), 1);
    await fs.writeFile(cachePath, priorCompressed);
    try {
      const priorRead = await serializer.readPack(packA, { skipParsingTables: true });
      expect(priorRead.packedFiles.map(({ name }) => name)).toEqual([packEntries[0]!.name]);

      const args = {
        game: "wh3",
        dataFolder,
        packNames: ["a.pack", "b.pack"],
        packPaths: [packB],
        userDataPath: userData,
        generation: 1,
      };
      const c = commands();
      await confirmNativeCommand("vanilla_pack_files_cache_ensure");

      const written = await c.vanillaPackFilesCacheEnsure(args);
      expect(written.status).toBe("written");
      expect(written.refreshed).toBe(1);
      const rustRaw = Buffer.from(await decompress(await fs.readFile(cachePath)));
      expect(Buffer.from(encodeVanillaPackFilesCache(expectedCache))).toEqual(rustRaw);
      expect(decodeVanillaPackFilesCache(rustRaw)).toEqual(expectedCache);
      const rustFile = await fs.readFile(cachePath);

      const renameSpy = vi.spyOn(fsSync.promises, "rename");
      const logSpy = vi.spyOn(console, "log").mockImplementation(() => undefined);
      try {
        const rustRead = await serializer.readPack(packB, { skipParsingTables: true });
        expect(rustRead.packedFiles.map(({ name }) => name)).toEqual([packEntries[1]!.name]);
        expect(logSpy).toHaveBeenCalledWith(`[readPack] vanilla index cache hit: b.pack`);
        await (await import("../src/vanillaPackFilesCache")).saveVanillaPackFilesCache();
        expect(await fs.readFile(cachePath)).toEqual(rustFile);
        expect(renameSpy).not.toHaveBeenCalled();
      } finally {
        logSpy.mockRestore();
        renameSpy.mockRestore();
      }

      const tsBytes = await compress(Buffer.from(encodeVanillaPackFilesCache(expectedCache)), 1);
      await fs.writeFile(cachePath, tsBytes);
      const before = await fs.readFile(cachePath);
      const beforeStat = await fs.stat(cachePath);
      const hit = await c.vanillaPackFilesCacheEnsure({ ...args, packPaths: undefined });
      const after = await fs.readFile(cachePath);
      const afterStat = await fs.stat(cachePath);
      expect(hit.status).toBe("hit");
      expect(after).toEqual(before);
      expect(afterStat.mtimeMs).toBe(beforeStat.mtimeMs);
    } finally {
      electronState.userData = previousUserData;
      asWritable(appData).currentGame = previousGame;
      appData.gamesToGameFolderPaths.wh3 = previousGamePaths;
      asWritable(appData).allVanillaPackNames = previousVanillaNames;
    }
  });

  it("opens a TS-written WDBC file with Rust and preserves field/row metadata", async () => {
    const root = await makeTemp();
    const identity = {
      game: "wh3",
      dbPackPath: "<TMP>\\db.pack",
      dbPackSize: 123,
      dbPackMtimeMs: 456.5,
      dbPackMtimeNs: "456500000",
      dbPackCtimeNs: "456500000",
      dbPackDev: "1",
      dbPackIno: "2",
      schemaHash: "synthetic-schema",
      sourceFormat: "packCore-exact",
      decoderRevision: "packCore-db-v2",
    };
    const schema: DBVersion = {
      version: wdbcInput.version,
      fields: [
        { name: "id", field_type: "I32", is_key: true },
        { name: "name", field_type: "StringU8", is_key: false },
      ],
    } as DBVersion;
    const textCell = (value: string): Field[] => [
      { type: "Int16", val: value.length } as Field,
      { type: "String", val: value } as Field,
    ];
    const built = buildVanillaDbCacheFromTables(
      [
        {
          packedFilePath: wdbcInput.tablePath,
          schema,
          packedFileVersion: wdbcInput.packedFileVersion,
          guid: wdbcInput.guid,
          rows: wdbcInput.rows.map(({ id, name }) => [[{ type: "I32", val: id } as Field], textCell(name)]),
        },
      ],
      identity,
    );
    const file = path.join(root, "vanilla-db-cache-wh3.bin");
    await fs.writeFile(file, built.bytes);
    frozenFiles["wdbc.bin"] = built.bytes;
    frozenReads.wdbc = { identity, table: wdbcInput.tablePath };
    const ts = dumpTsDb(file, identity);
    expect(ts.status).toBe("ready");
    expect(ts.summary).toMatchObject({ game: "wh3", dbPackPath: "<TMP>\\db.pack" });
    const table = ts.tables?.[wdbcInput.tablePath];
    expect(table).toBeDefined();
    const tableMeta = table!.meta as {
      rowCount: number;
      schemaVersion: number;
      packedFileVersion: number;
      guid: string;
    };
    assertOrRegenerateGolden(path.join(process.cwd(), "test/fixtures/cacheParity/wdbc/synthetic/golden.json"), {
      tablePath: ts.tablePaths?.[0],
      rowCount: tableMeta.rowCount,
      schemaVersion: tableMeta.schemaVersion,
      packedFileVersion: tableMeta.packedFileVersion,
      guid: tableMeta.guid,
      rows: table!.typed && "ok" in table!.typed ? table!.typed.ok : null,
    });
    if (!addonEnabled) {
      console.info("Skipping Rust WDBC reader because WHMM_NATIVE=off; TS fixture/reference was checked.");
      return;
    }
    await confirmNativeCommand("vanilla_db_cache_open");
    expect(await dumpRustDb(file, identity)).toEqual(ts);
    const staleIdentity = { ...identity, schemaHash: "stale-schema" };
    expect(dumpTsDb(file, staleIdentity).status).toBe("miss");
    expect(await dumpRustDb(file, staleIdentity)).toEqual({ status: "miss" });
  });

  it("builds a TS WDBC cache through the disk store in isolated userData", async () => {
    if (!addonEnabled) {
      console.info(
        "Skipping WDBC store build because schema loading requires the addon; the TS format fixture ran above.",
      );
      return;
    }
    const root = await makeTemp();
    const userData = path.join(root, "userdata");
    const dataFolder = path.join(root, "data");
    await fs.mkdir(userData);
    await fs.mkdir(dataFolder);
    const previousUserData = electronState.userData;
    const { default: appData } = await import("../src/appData");
    const originalGame = appData.currentGame;
    const originalFolder = appData.gamesToGameFolderPaths.wh3;
    let store: typeof import("../src/vanillaDbCache/store") | undefined;
    try {
      electronState.userData = userData;
      asWritable(appData).currentGame = "wh3";
      appData.gamesToGameFolderPaths.wh3 = { ...originalFolder, dataFolder };
      const { DBNameToDBVersions, initializeAllSchemaForGame } = await import("../src/schema");
      await initializeAllSchemaForGame("wh3");
      const versions = DBNameToDBVersions.wh3[wdbcStoreInput.dbName];
      const schema = versions?.find(
        (version) =>
          version.version === wdbcStoreInput.schemaVersion &&
          version.fields.length === 1 &&
          version.fields[0].field_type === wdbcStoreInput.fieldType,
      );
      if (!schema) throw new Error(`The bundled WH3 schema fixture changed: ${wdbcStoreInput.dbName}.`);
      const tablePath = wdbcStoreInput.tablePath;
      const dbPackPath = path.join(dataFolder, "db.pack");
      const tableBytes = Buffer.concat([
        versionBlock(schema.version),
        Buffer.from([1]),
        i32(1),
        i32(wdbcStoreInput.rowValue),
      ]);
      await writeRawPack(dbPackPath, [{ name: tablePath, buffer: tableBytes }], metadata);
      await fs.utimes(dbPackPath, wdbcStoreInput.dbPackMtimeSeconds, wdbcStoreInput.dbPackMtimeSeconds);

      store = await import("../src/vanillaDbCache/store");
      const reader = await store.getVanillaDbCacheReader();
      expect(reader).toBeDefined();
      expect(reader!.listTablePaths()).toEqual([tablePath]);
      expect(reader!.getTypedTableRows(tablePath)).toEqual([{ [schema.fields[0].name]: 42 }]);
      const cachePath = store.getVanillaDbCacheFilePath("wh3");
      const ts = dumpTsDb(cachePath);
      expect(ts.status).toBe("ready");
      expect(ts.tablePaths).toEqual([tablePath]);
      const table = ts.tables?.[tablePath];
      const identity = (await import("../src/vanillaCacheIdentity")).getCanonicalFileIdentity(dbPackPath)!;
      expect(ts.summary).toMatchObject({
        game: "wh3",
        dbPackPath: identity.path,
        dbPackSize: Number(identity.size),
        dbPackMtimeMs: identity.mtimeMs,
        dbPackMtimeNs: identity.mtimeNs.toString(10),
        dbPackCtimeNs: identity.ctimeNs.toString(10),
        dbPackDev: identity.dev.toString(10),
        dbPackIno: identity.ino.toString(10),
        sourceFormat: "packCore-exact",
        decoderRevision: "packCore-db-v2",
      });
      expect(Object.keys(ts.summary ?? {})).toEqual(
        expect.arrayContaining([
          "game",
          "dbPackPath",
          "dbPackSize",
          "dbPackMtimeMs",
          "dbPackMtimeNs",
          "dbPackCtimeNs",
          "dbPackDev",
          "dbPackIno",
          "schemaHash",
          "sourceFormat",
          "decoderRevision",
        ]),
      );
      const tableMeta = table?.meta as {
        rowCount: number;
        schemaVersion: number;
        packedFileVersion: number | null;
        guid: string | null;
        columns: Array<{ name: string; fieldType: string; isKey?: boolean }>;
      };
      assertOrRegenerateGolden(path.join(process.cwd(), "test/fixtures/cacheParity/wdbc/store/golden.json"), {
        identityFields: [
          "game",
          "dbPackPath",
          "dbPackSize",
          "dbPackMtimeMs",
          "dbPackMtimeNs",
          "dbPackCtimeNs",
          "dbPackDev",
          "dbPackIno",
          "schemaHash",
          "sourceFormat",
          "decoderRevision",
        ],
        tablePath: ts.tablePaths?.[0],
        table: {
          rowCount: tableMeta.rowCount,
          schemaVersion: tableMeta.schemaVersion,
          packedFileVersion: tableMeta.packedFileVersion,
          guid: tableMeta.guid,
          columns: tableMeta.columns.map(({ name, fieldType, isKey }) => ({ name, fieldType, isKey: !!isKey })),
        },
        rows: table?.typed && "ok" in table.typed ? table.typed.ok : null,
      });
      await confirmNativeCommand("vanilla_db_cache_open");
      expect(await dumpRustDb(cachePath)).toEqual(ts);
    } finally {
      store?.closeVanillaDbCacheReaders();
      asWritable(appData).currentGame = originalGame;
      appData.gamesToGameFolderPaths.wh3 = originalFolder;
      electronState.userData = previousUserData;
    }
  });

  it("opens a TS-written WLCC file with Rust and preserves ordered overrides and provenance", async () => {
    const root = await makeTemp();
    const bytes = buildVanillaLocCacheBytes(
      wlccInput.entries as unknown as Parameters<typeof buildVanillaLocCacheBytes>[0],
    );
    const file = path.join(root, "vanilla-loc-cache-wh3-0123456789abcdef.bin");
    await fs.writeFile(file, bytes);
    frozenFiles["wlcc.bin"] = bytes;
    const ts = dumpTsLoc(file);
    expect(ts.status).toBe("ready");
    frozenReads.wlcc = { keys: Object.keys(ts.gets ?? {}) };
    assertOrRegenerateGolden(path.join(process.cwd(), "test/fixtures/cacheParity/wlcc/ordered-overrides/golden.json"), {
      override: ts.gets?.shared_key && "ok" in ts.gets.shared_key ? ts.gets.shared_key.ok : null,
      entries: ts.entries?.map((entry) => [entry.key, entry.rank, entry.sourceLabel, entry.rowIndex]),
    });
    if (!addonEnabled) {
      console.info("Skipping Rust WLCC reader because WHMM_NATIVE=off; TS fixture/reference was checked.");
      return;
    }
    await confirmNativeCommand("vanilla_loc_cache_open");
    expect(await dumpRustLoc(file, { getKeys: Object.keys(ts.gets ?? {}) })).toEqual(ts);
  });

  it("refreshes vanilla paths when ordered manifest names change at the same count", async () => {
    const root = await makeTemp();
    for (const name of new Set([
      ...pathMemoInput.firstPackNames,
      ...pathMemoInput.secondPackNames,
      ...pathMemoInput.reorderedPackNames,
    ])) {
      await fs.writeFile(path.join(root, name), Buffer.alloc(0));
    }
    const { getVanillaPackPathsFor } = await import("../src/utility/vanillaPackPaths");
    const first = getVanillaPackPathsFor("wh3", root, pathMemoInput.firstPackNames).map((file) => path.basename(file));
    const second = getVanillaPackPathsFor("wh3", root, pathMemoInput.secondPackNames).map((file) =>
      path.basename(file),
    );
    expect(first).toEqual(pathMemoInput.firstPackNames);
    expect(second).toEqual(pathMemoInput.expectedRustPackNames);
    const reordered = getVanillaPackPathsFor("wh3", root, pathMemoInput.reorderedPackNames).map((file) =>
      path.basename(file),
    );
    expect(reordered).toEqual(pathMemoInput.reorderedPackNames);

    await fs.rm(path.join(root, "b.pack"));
    const otherGame = getVanillaPackPathsFor("wh2", root, pathMemoInput.firstPackNames).map((file) => path.basename(file));
    expect(otherGame).toEqual(["a.pack"]);

    const otherRoot = path.join(root, "other");
    await fs.mkdir(otherRoot);
    await fs.writeFile(path.join(otherRoot, "a.pack"), Buffer.alloc(0));
    const otherPath = getVanillaPackPathsFor("wh3", otherRoot, pathMemoInput.firstPackNames);
    expect(otherPath).toEqual([path.join(otherRoot, "a.pack")]);

    assertOrRegenerateGolden(path.join(process.cwd(), "test/fixtures/cacheParity/wvpi/path-memo/golden.json"), {
      tsFirstPackNames: first,
      tsSecondPackNames: second,
      tsReorderedPackNames: reordered,
      tsOtherGamePackNames: otherGame,
      tsOtherPathPackNames: otherPath.map((file) => path.basename(file)),
    });
  });

  // Records every reader call and its answer (the tests above compare these readers with the TypeScript ones).
  it.skipIf(!addonEnabled)("freezes the caches and the reader answers for the Rust replay", async () => {
    const root = await makeTemp();
    const calls: { command: string; args: Record<string, unknown>; answer?: unknown; error?: boolean }[] = [];
    const methods = commands() as unknown as Record<string, (args: unknown) => Promise<unknown>>;
    const record = async <T>(method: string, args: Record<string, unknown>) => {
      const command = method.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`);
      const file = typeof args.path === "string" ? args.path : undefined;
      const call = { command, args: file ? { ...args, path: path.basename(file) } : args };
      try {
        const answer = await methods[method](args);
        calls.push({ ...call, answer });
        return answer as T;
      } catch {
        calls.push({ ...call, error: true });
        return undefined;
      }
    };
    const put = async (name: string, bytes: Uint8Array) => {
      const file = path.join(root, name);
      await fs.writeFile(file, bytes);
      return file;
    };

    const wvpi = frozenReads.wvpi as { identity: VanillaPackIndexIdentity; probes: IndexProbes };
    const index = await put("wvpi.raw", await compress(Buffer.from(frozenFiles["wvpi.raw"]), 1));
    await record("vanillaPackIndexOpen", { path: index, identity: wvpi.identity });
    await record("vanillaPackIndexFind", { path: index, files: wvpi.probes.files });
    for (const prefix of wvpi.probes.prefixes) {
      await record("vanillaPackIndexFilesUnderPrefix", { path: index, prefix });
      await record("vanillaPackIndexPacksUnderPrefix", { path: index, prefix });
    }
    for (const { prefix, offset, limit } of wvpi.probes.trees) {
      await record("vanillaPackIndexTreeChildren", { path: index, prefix, offset, limit });
      await record("vanillaPackIndexTreeChildrenAll", { path: index, prefix });
    }
    for (const search of wvpi.probes.searches) await record("vanillaPackIndexSearch", { path: index, ...search });
    for (const matching of wvpi.probes.matchings)
      await record("vanillaPackIndexFilesMatching", { path: index, ...matching });
    await record("vanillaCacheClose", { path: index });
    const stale = { ...wvpi.identity, manifestSize: wvpi.identity.manifestSize + 1 };
    await record("vanillaPackIndexOpen", { path: index, identity: stale });
    await record("vanillaCacheClose", { path: index });

    const wdbc = frozenReads.wdbc as { identity: Record<string, unknown>; table: string };
    const db = await put("wdbc.bin", frozenFiles["wdbc.bin"]);
    await record("vanillaDbCacheOpen", { path: db, identity: wdbc.identity });
    await record("vanillaDbCacheTablePaths", { path: db });
    await record("vanillaDbCacheTableMeta", { path: db, table: wdbc.table });
    for (const column of ["id", "name"])
      for (const kind of ["strings", "numbers", "i64Strings"])
        await record("vanillaDbCacheColumn", { path: db, table: wdbc.table, column, kind });
    await record("vanillaDbCacheTypedRows", { path: db, table: wdbc.table });
    await record("vanillaCacheClose", { path: db });
    await record("vanillaDbCacheOpen", { path: db, identity: { ...wdbc.identity, schemaHash: "stale-schema" } });
    await record("vanillaCacheClose", { path: db });

    const loc = await put("wlcc.bin", frozenFiles["wlcc.bin"]);
    await record("vanillaLocCacheOpen", { path: loc });
    await record("vanillaLocCacheEntries", { path: loc, offset: 0, limit: 20000 });
    await record("vanillaLocCacheGet", { path: loc, keys: (frozenReads.wlcc as { keys: string[] }).keys });
    await record("vanillaCacheClose", { path: loc });

    freezeRustFiles("cacheParity", frozenFiles, { calls }, root);
  });
});
