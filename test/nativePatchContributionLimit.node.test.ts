// The 160 MiB bound on a contribution Save Changes keeps from an earlier output pack, on both engines (a contribution that
// size is too large for a fixture, so it is built here).
import { describe, expect, it, vi } from "vitest";

import { getNativeBinding, getNativeMode } from "../src/native/loader";
import { buildFixture, edge, node, saveNode, textEntry } from "./helpers/flowParity/cases/lib";
import { baseModEntries, run, standardSchemas } from "./helpers/flowParity/cases/data";
import { runFlowEngine } from "./helpers/flowParity/engine";

vi.mock("../src/native/zstd", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../src/native/zstd")>()),
  decompress: vi.fn(async (input: Uint8Array) => input),
}));
vi.mock("../src/vanillaPackIndex/store", async () => ({
  ...(await vi.importActual<typeof import("../src/vanillaPackIndex/store")>("../src/vanillaPackIndex/store")),
  getVanillaPackIndex: async () =>
    (await import("./helpers/flowParity/vanillaIndexMock")).getVanillaPackIndexFromFixture(),
}));
vi.mock("../src/vanillaDbCache/store", async () => ({
  ...(await vi.importActual<typeof import("../src/vanillaDbCache/store")>("../src/vanillaDbCache/store")),
  fillVanillaTablesFromCache: async (_pack: unknown, prefixes: string[]) => ({
    servedTablePaths: [],
    unservedPrefixes: [...prefixes],
  }),
}));

const isAddonOn = () => getNativeMode() !== "off" && getNativeBinding() !== undefined;
const NAME = "whmm_patch_contributions/v1/big.wh3patchcontrib.json";
const LIMIT = 160 * 1024 * 1024;

describe("Save Changes: the bound on a contribution kept from an earlier output", () => {
  it.skipIf(!isAddonOn())(
    "refuses a contribution above 160 MiB with TypeScript's text on both engines and keeps one at the limit",
    async () => {
      const build = (size: number, name: string) =>
        buildFixture({
          name,
          description: "built by the test",
          context: "launch",
          packs: { "units_mod.pack": baseModEntries() },
          seedPacks: { "whmm_flows/out.pack": [textEntry(NAME, Buffer.alloc(size))] },
          environment: { schemas: standardSchemas() },
          runs: [
            run(
              [
                node("packs", "packedfiles", { textValue: "units_mod.pack" }),
                node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
                saveNode("save", "out"),
              ],
              [edge("packs", "land"), edge("land", "save")],
            ),
          ],
          nodes: ["savechanges", "packedfiles", "tableselectiondropdown"],
        });
      const over = await build(LIMIT + 1, "contribution-over");
      const tsOver = await runFlowEngine("ts", over);
      const rustOver = await runFlowEngine("rust", over);
      const message = `Failed to save pack file: uncompressed payload ${NAME} exceeds the ${LIMIT}-byte limit`;
      expect(tsOver.runs[0].nodes.save.error).toBe(message);
      expect(rustOver.runs[0].nodes.save.error).toBe(message);
      const exact = await build(LIMIT, "contribution-exact");
      const tsExact = await runFlowEngine("ts", exact);
      const rustExact = await runFlowEngine("rust", exact);
      expect(tsExact.runs[0].nodes.save.success).toBe(true);
      expect(rustExact.runs[0].nodes.save.success).toBe(true);
      expect(rustExact.files).toEqual(tsExact.files);
    },
    300_000,
  );
});
