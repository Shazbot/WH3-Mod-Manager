import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { assertOrRegenerateGolden, verifyFixtureManifest } from "./helpers/cacheParity/manifest";

const state = vi.hoisted(() => ({
  userData: "",
  dataFolder: "",
  packedFileRecords: [] as Array<{ name: string; version?: number | null }>,
  diskCache: undefined as unknown,
  writes: [] as Array<{ path: string; value: unknown }>,
}));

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
  },
}));
vi.mock("../src/packFileSerializer", () => ({
  getPackViewData: vi.fn(),
  readPack: vi.fn(async (_packPath: string, options?: { skipParsingTables?: boolean }) => {
    return options?.skipParsingTables
      ? { packedFiles: state.packedFileRecords.map(({ name }) => ({ name })) }
      : { packedFiles: state.packedFileRecords };
  }),
}));
vi.mock("../src/utility/jsonDiskCache", () => ({
  readJsonDiskCache: vi.fn(async () => state.diskCache),
  writeJsonDiskCache: vi.fn(async (cachePath: string, value: unknown) => {
    state.writes.push({ path: cachePath, value });
    return true;
  }),
}));

const fixtures = path.join(process.cwd(), "test/fixtures/cacheParity/default-versions");
let temporaryRoot = "";

afterEach(async () => {
  vi.resetModules();
  if (temporaryRoot) await fs.rm(temporaryRoot, { recursive: true, force: true });
  temporaryRoot = "";
});

const startFixture = async () => {
  verifyFixtureManifest(path.join(process.cwd(), "test/fixtures/cacheParity/manifest.json"));
  temporaryRoot = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-default-versions-"));
  state.userData = path.join(temporaryRoot, "userData");
  state.dataFolder = path.join(temporaryRoot, "data");
  await fs.mkdir(state.dataFolder);
  await fs.mkdir(state.userData);
  const packPath = path.join(state.dataFolder, "db.pack");
  await fs.writeFile(packPath, "synthetic db pack");
  await fs.utimes(packPath, new Date(1_700_000_000_000), new Date(1_700_000_000_000));
  state.packedFileRecords = [
    { name: "db\\versioned_tables\\data__", version: 4 },
    { name: "db\\unversioned_tables\\data__", version: 0 },
    { name: "db\\header_only_tables\\data__" },
    { name: "db\\repeated_tables\\data__", version: 1 },
    { name: "db\\repeated_tables\\other", version: 7 },
    { name: "db\\broken", version: 9 },
    { name: "unusedtables\\ignored_tables\\data__", version: 6 },
  ];
  state.diskCache = undefined;
  state.writes = [];
  return { packPath };
};

describe("S9 default table versions parity fixtures", () => {
  it("pins synthetic db.pack parsing, the recipe-A disk cache key and content", async () => {
    const { packPath } = await startFixture();
    const { getDefaultTableVersions } =
      await vi.importActual<typeof import("../src/packsDataLoader")>("../src/packsDataLoader");
    const versions = await getDefaultTableVersions();
    const write = state.writes[0];
    const stored = write.value as Record<
      string,
      { dbPackSize: number; dbPackMtimeMs: number; tableNameToVersion: Record<string, number> }
    >;
    assertOrRegenerateGolden(path.join(fixtures, "store/golden.json"), {
      versions,
      cachePath: "<TMP>\\userData\\default-table-versions-cache.bin",
      cache: {
        dbPackSize: (await fs.stat(packPath)).size,
        dbPackMtimeMs: (await fs.stat(packPath)).mtimeMs,
        tableNameToVersion: stored.wh3.tableNameToVersion,
      },
      diskJson: stored,
      rules: [
        "missing header version becomes 0",
        "last file for a table wins",
        "only parseable live db\\ table paths are included",
      ],
    });
    expect(versions).toEqual({
      versioned_tables: 4,
      unversioned_tables: 0,
      header_only_tables: 0,
      repeated_tables: 7,
    });
    expect(write.path).toBe(path.join(state.userData, "default-table-versions-cache.bin"));
  });
});
