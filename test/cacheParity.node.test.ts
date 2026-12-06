import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { getNativeBinding } from "../src/native/loader";
import { writeRawPack } from "../src/packCore/packFile";
import { compress } from "../src/native/zstd";
import {
  buildVanillaPackIndex,
  encodeVanillaPackIndex,
  type VanillaPackIndexIdentity,
} from "../src/vanillaPackIndex/format";
import {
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
        "D-VANILLA-PATHS-MEMO",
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
        "wvpi/path-memo",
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
      appData.currentGame = "wh3";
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
      appData.currentGame = originalGame;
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
    const ts = dumpTsLoc(file);
    expect(ts.status).toBe("ready");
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

  it("records the accepted TS stale-path behavior when vanilla names change at the same count", async () => {
    const root = await makeTemp();
    for (const name of new Set([...pathMemoInput.firstPackNames, ...pathMemoInput.secondPackNames])) {
      await fs.writeFile(path.join(root, name), Buffer.alloc(0));
    }
    const { getVanillaPackPathsFor } = await import("../src/utility/vanillaPackPaths");
    const first = getVanillaPackPathsFor("wh3", root, pathMemoInput.firstPackNames).map((file) => path.basename(file));
    const second = getVanillaPackPathsFor("wh3", root, pathMemoInput.secondPackNames).map((file) =>
      path.basename(file),
    );
    assertOrRegenerateGolden(path.join(process.cwd(), "test/fixtures/cacheParity/wvpi/path-memo/golden.json"), {
      tsFirstPackNames: first,
      tsSecondPackNames: second,
      rustPackNames: pathMemoInput.expectedRustPackNames,
    });
  });
});
