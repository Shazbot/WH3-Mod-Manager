import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import * as zlib from "node:zlib";
import { afterEach, describe, expect, it, vi } from "vitest";

import appData from "../src/appData";
import { DBNameToDBVersions } from "../src/schema";
import { assertOrRegenerateGolden, verifyFixtureManifest } from "./helpers/cacheParity/manifest";
import { i32, s8, schemaVersion, versionBlock, writePack } from "./helpers/vanillaCacheSynthetic";

const state = vi.hoisted(() => ({ userData: "", dataFolder: "" }));
vi.mock("electron", () => ({ app: { getPath: () => state.userData } }));
vi.mock("../src/appData", () => ({
  default: {
    currentGame: "wh3",
    gamesToGameFolderPaths: {
      wh3: {
        get dataFolder() {
          return state.dataFolder;
        },
      },
    },
    packsData: [],
    allVanillaPackNames: new Set<string>(),
  },
}));
const fixtureRoot = path.join(process.cwd(), "test/fixtures/cacheParity/default-versions/pack-store");
const tableBuffer = (version: number | undefined, value: string) =>
  Buffer.concat([...(version === undefined ? [] : [versionBlock(version)]), Buffer.from([1]), i32(1), s8(value)]);
const tableField = (name: string) => schemaVersion(1, [[name, "StringU8"]]);

let temporaryRoot = "";
const tableNames = ["versioned_tables", "unversioned_tables", "repeated_tables"];

const buildSyntheticPack = async () => {
  verifyFixtureManifest(path.join(process.cwd(), "test/fixtures/cacheParity/manifest.json"));
  temporaryRoot = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-default-versions-pack-"));
  state.userData = path.join(temporaryRoot, "userData");
  state.dataFolder = path.join(temporaryRoot, "data");
  await fs.mkdir(state.userData);
  await fs.mkdir(state.dataFolder);
  const packPath = await writePack(state.dataFolder, "db.pack", [
    { name: "db\\versioned_tables\\data__", buffer: tableBuffer(4, "versioned") },
    { name: "db\\unversioned_tables\\data__", buffer: tableBuffer(undefined, "unversioned") },
    { name: "db\\header_only_tables\\data__", buffer: tableBuffer(12, "no-schema") },
    { name: "db\\repeated_tables\\data__", buffer: tableBuffer(1, "old") },
    { name: "db\\repeated_tables\\other", buffer: tableBuffer(7, "new") },
    { name: "db\\broken", buffer: tableBuffer(8, "invalid-path") },
    { name: "unusedtables\\ignored_tables\\data__", buffer: tableBuffer(6, "inert") },
  ]);
  await fs.utimes(packPath, new Date(1_700_000_000_000), new Date(1_700_000_000_000));
  return packPath;
};

const setSyntheticSchema = () => {
  DBNameToDBVersions.wh3.versioned_tables = [schemaVersion(4, [["key", "StringU8"]])];
  DBNameToDBVersions.wh3.unversioned_tables = [schemaVersion(0, [["key", "StringU8"]])];
  DBNameToDBVersions.wh3.repeated_tables = [schemaVersion(7, [["key", "StringU8"]]), tableField("key")];
};

afterEach(async () => {
  vi.resetModules();
  for (const name of tableNames) delete DBNameToDBVersions.wh3[name];
  if (temporaryRoot) await fs.rm(temporaryRoot, { recursive: true, force: true });
  temporaryRoot = "";
});

describe("S9 default table versions from a binary synthetic db.pack", () => {
  it.skipIf(process.env.WHMM_NATIVE === "off")(
    "parses the synthetic pack and persists the compressed disk cache content and key",
    async () => {
      const packPath = await buildSyntheticPack();
      setSyntheticSchema();
      const { getDefaultTableVersions } =
        await vi.importActual<typeof import("../src/packsDataLoader")>("../src/packsDataLoader");
      const versions = await getDefaultTableVersions();
      const stat = await fs.stat(packPath);
      const cacheBytes = await fs.readFile(path.join(state.userData, "default-table-versions-cache.bin"));
      const diskContent = JSON.parse(zlib.zstdDecompressSync(cacheBytes).toString("utf8")) as Record<
        string,
        { dbPackSize: number; dbPackMtimeMs: number; tableNameToVersion: Record<string, number> }
      >;
      const result = {
        versions,
        cacheKey: { dbPackSize: stat.size, dbPackMtimeMs: stat.mtimeMs },
        diskEntry: diskContent.wh3,
      };
      assertOrRegenerateGolden(path.join(fixtureRoot, "golden.json"), result);
      expect(versions).toEqual({
        versioned_tables: 4,
        unversioned_tables: 0,
        header_only_tables: 0,
        repeated_tables: 7,
      });
      expect(diskContent.wh3.tableNameToVersion.header_only_tables).toBe(0);
    },
  );

  it.skipIf(process.env.WHMM_NATIVE === "off")(
    "records the pre-schema zero-map race against the header-derived Rust expectation",
    async () => {
      for (const name of tableNames) delete DBNameToDBVersions.wh3[name];
      const packPath = await buildSyntheticPack();
      const { getDefaultTableVersions } =
        await vi.importActual<typeof import("../src/packsDataLoader")>("../src/packsDataLoader");
      const beforeSchema = await getDefaultTableVersions();
      setSyntheticSchema();
      const afterSchema = await getDefaultTableVersions();
      const stat = await fs.stat(packPath);
      const cacheBytes = await fs.readFile(path.join(state.userData, "default-table-versions-cache.bin"));
      const diskContent = JSON.parse(zlib.zstdDecompressSync(cacheBytes).toString("utf8")) as Record<
        string,
        { dbPackSize: number; dbPackMtimeMs: number; tableNameToVersion: Record<string, number> }
      >;
      const result = {
        differenceId: "D-DEFAULT-VERSIONS-RACE",
        dbPack: { size: stat.size, mtimeMs: stat.mtimeMs },
        tsBeforeSchema: beforeSchema,
        tsAfterSchemaInitialization: afterSchema,
        persistedTsMap: diskContent.wh3.tableNameToVersion,
        expectedRustHeaderMap: {
          versioned_tables: 4,
          unversioned_tables: 0,
          header_only_tables: 0,
          repeated_tables: 7,
        },
      };
      assertOrRegenerateGolden(
        path.join(process.cwd(), "test/fixtures/cacheParity/default-versions/race/golden.json"),
        result,
      );
      expect(beforeSchema).toEqual({
        versioned_tables: 0,
        unversioned_tables: 0,
        header_only_tables: 0,
        repeated_tables: 0,
      });
      expect(afterSchema).toEqual(beforeSchema);
      expect(diskContent.wh3.tableNameToVersion).toEqual(beforeSchema);
      expect(result.expectedRustHeaderMap).not.toEqual(afterSchema);
    },
  );
});
