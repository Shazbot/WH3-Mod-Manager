import * as fs from "node:fs";
import * as nodePath from "node:path";
import { afterAll, describe, expect, it, vi } from "vitest";
import { materializeExpected, runScenario, type ScenarioRow, type ScenarioTable } from "./helpers/wh3AssetHostIpcScenarioDriver";

// The driver registers its mock factories on globalThis; the factories below run lazily, once per row.
const mocks = () => (globalThis as any).__whmmScenarioMocks;

vi.mock("electron", () => mocks().electron());
vi.mock("../src/wh3AssetHostClient", async (importOriginal) => mocks().client(await importOriginal()));
vi.mock("../src/appData", () => mocks().appData());
vi.mock("../src/modFunctions", () => mocks().modFunctions());
vi.mock("../src/supportedGames", () => mocks().supportedGames());
vi.mock("../src/assetProtocol", async (importOriginal) => mocks().assetProtocol(await importOriginal()));
vi.mock("../src/mainWindows", () => mocks().mainWindows());
vi.mock("../src/openDialog", () => mocks().openDialog());
vi.mock("../src/wh3AssetHostPacks", async (importOriginal) => mocks().packs(await importOriginal()));
vi.mock("../src/vanillaPackFilesCache", () => mocks().vanillaPackFilesCache());
vi.mock("../src/wh3AssetHostVanillaCache", () => mocks().vanillaCache());
vi.mock("../src/packFileSerializer", () => mocks().packFileSerializer());
vi.mock("../src/native/zstd", () => mocks().zstd());
vi.mock("../src/schema", () => mocks().schema());
vi.mock("../src/utility/dbRowCells", () => mocks().dbRowCells());
vi.mock("../src/visuals/unitPainterPack", async (importOriginal) => mocks().unitPainterPack(await importOriginal()));

const fixturePath = nodePath.join(__dirname, "fixtures", "wh3AssetHostIpcScenarios.json");
const table = JSON.parse(fs.readFileSync(fixturePath, "utf8")) as ScenarioTable;
// `WHMM_UPDATE_SCENARIOS=1` re-records every key present in a row's `expect` from the current TypeScript behaviour.
const update = process.env.WHMM_UPDATE_SCENARIOS === "1";
const isWindows = process.platform === "win32";

describe("WH3AssetHost IPC scenario table", () => {
  it("has uniquely named, well-formed rows", () => {
    const names = new Set<string>();
    for (const row of table.rows) {
      expect(row.name, "row name").toMatch(/^[A-Za-z0-9_]+$/);
      expect(names.has(row.name), `duplicate row ${row.name}`).toBe(false);
      names.add(row.name);
      expect(Array.isArray(row.steps), `${row.name} steps`).toBe(true);
      expect(typeof row.expect, `${row.name} expect`).toBe("object");
      for (const key of Object.keys(row.expectRust ?? {})) {
        expect(Object.keys(row.expect), `${row.name} expectRust.${key} overrides a key of expect`).toContain(key);
      }
    }
    expect(table.rows.length).toBeGreaterThan(0);
  });

  const run = (row: ScenarioRow) =>
    it(row.name, async () => {
      const observed = await runScenario(row);
      for (const key of Object.keys(row.expect)) {
        if (update) row.expect[key] = observed[key];
        else expect(observed[key], `${row.name}: ${key}`).toEqual(materializeExpected(row.expect[key], () => expect.any(String)));
      }
    });

  for (const row of table.rows) {
    if (row.adapterOnly) it.todo(row.name);
    else if (row.windowsOnly && !isWindows) it.skip(row.name, () => undefined);
    else run(row);
  }

  afterAll(() => {
    if (update) fs.writeFileSync(fixturePath, `${JSON.stringify(table, null, 2)}\n`);
  });
});
