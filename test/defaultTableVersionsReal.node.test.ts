import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import appData from "../src/appData";
import { clearSchemaCache, initializeAllSchemaForGame } from "../src/schema";
import { assertOrRegenerateGolden } from "./helpers/cacheParity/manifest";
import input from "./fixtures/cacheParity/default-versions/real-wh3/input.json";
import { writableAppData } from "./helpers/writableAppData";

const state = vi.hoisted(() => ({ userData: "" }));
vi.mock("electron", () => ({ app: { getPath: () => state.userData } }));

const database = input.path;
if (process.env.WHMM_CACHE_PARITY_REAL !== "1") {
  console.info(
    "Skipping installed WH3 db.pack parity; set WHMM_CACHE_PARITY_REAL=1 to run the read-only corpus check.",
  );
}
let temporaryRoot = "";

afterEach(async () => {
  vi.resetModules();
  clearSchemaCache();
  if (temporaryRoot) await fs.promises.rm(temporaryRoot, { recursive: true, force: true });
  temporaryRoot = "";
});

describe("S9 real WH3 default table versions check", () => {
  it.skipIf(process.env.WHMM_CACHE_PARITY_REAL !== "1")(
    "matches the audited installed db.pack identity and map summary",
    async () => {
      const { getNativeBinding } = await import("../src/native/loader");
      if (!getNativeBinding()) {
        console.info("Skipping installed WH3 db.pack parity: the native addon is unavailable.");
        return;
      }
      if (!fs.existsSync(database)) {
        console.info(`Skipping installed WH3 db.pack parity: input is absent at ${database}.`);
        return;
      }
      const stat = fs.statSync(database);
      const inputHash = createHash("sha256").update(fs.readFileSync(database)).digest("hex");
      if (stat.size !== input.size || stat.mtimeMs !== input.mtimeMs || inputHash !== input.sha256) {
        console.info("Skipping installed WH3 db.pack parity: audited input identity changed.", {
          size: stat.size,
          mtimeMs: stat.mtimeMs,
          sha256: inputHash,
        });
        return;
      }

      temporaryRoot = await fs.promises.mkdtemp(path.join(os.tmpdir(), "whmm-real-default-versions-"));
      state.userData = path.join(temporaryRoot, "userData");
      await fs.promises.mkdir(state.userData);
      const previousGame = appData.currentGame;
      const previousFolder = appData.gamesToGameFolderPaths.wh3.dataFolder;
      const previousPacks = appData.packsData;
      try {
        writableAppData().currentGame = "wh3";
        appData.gamesToGameFolderPaths.wh3.dataFolder = path.dirname(database);
        appData.packsData = [];
        clearSchemaCache();
        await initializeAllSchemaForGame("wh3");
        const { getDefaultTableVersions } =
          await vi.importActual<typeof import("../src/packsDataLoader")>("../src/packsDataLoader");
        const map = await getDefaultTableVersions();
        const versionedCount = Object.values(map ?? {}).filter((version) => version !== 0).length;
        expect(Object.keys(map ?? {})).toHaveLength(1604);
        expect(versionedCount).toBe(568);
        expect(map?.autoresolver_unit_group_categories_enums_tables).toBe(0);
        assertOrRegenerateGolden(
          path.join(process.cwd(), "test/fixtures/cacheParity/default-versions/real-wh3/golden.json"),
          {
            input: { size: stat.size, mtimeMs: stat.mtimeMs, sha256: inputHash },
            map: {
              sha256: createHash("sha256").update(JSON.stringify(map)).digest("hex"),
              tableCount: Object.keys(map ?? {}).length,
              nonzeroVersionCount: versionedCount,
              rawHeaderVersionCount: input.expectedVersionedTables,
            },
            note: "One raw header-versioned table is absent from the bundled schema, so TS stores its version as 0.",
          },
        );
      } finally {
        writableAppData().currentGame = previousGame;
        appData.gamesToGameFolderPaths.wh3.dataFolder = previousFolder;
        appData.packsData = previousPacks;
      }
    },
  );
});
