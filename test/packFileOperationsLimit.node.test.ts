// The 512 MB cap of Pack File Operations on both engines: a real pack whose files add up to 512.5 MB (too large to keep as
// a fixture, so it is built here and left in the temp roots the engines use).
import { describe, expect, it, vi } from "vitest";

import { getNativeBinding, getNativeMode } from "../src/native/loader";
import { buildFixture, edge, node, textEntry } from "./helpers/flowParity/cases/lib";
import { run } from "./helpers/flowParity/cases/data";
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

const REFUSAL =
  "Copying big_mod.pack would carry 513MB into the output pack, above the 512MB limit. Point this node at the pack you are changing rather than at every enabled mod.";

describe("Pack File Operations: the 512 MB copy limit", () => {
  it.skipIf(!isAddonOn())(
    "refuses with TypeScript's text on both engines, and a pack below the limit still copies",
    async () => {
      const fixture = await buildFixture({
        name: "pack-file-operations-limit",
        description: "built by the test",
        packs: {
          // 512 MB + 512 KB of payload: Math.round(512.5) is 513.
          "big_mod.pack": [
            textEntry("big.bin", Buffer.alloc(512 * 1024 * 1024 + 512 * 1024)),
            textEntry("small.txt", "small"),
          ],
          "small_mod.pack": [textEntry("small.txt", "small")],
        },
        environment: { enabledMods: ["big_mod.pack", "small_mod.pack"] },
        runs: [
          run(
            [
              node("big", "packedfiles", { textValue: "big_mod.pack" }),
              node("small", "packedfiles", { textValue: "small_mod.pack" }),
              node("cap", "packfileoperations", {
                fileOperations: [
                  { id: "c1", operation: "copy", targetMatch: "name", target: "small.txt", destination: "c\\{name}" },
                ],
              }),
              node("ok", "packfileoperations", {
                fileOperations: [
                  { id: "c1", operation: "copy", targetMatch: "name", target: "small.txt", destination: "c\\{name}" },
                ],
              }),
            ],
            [edge("big", "cap"), edge("small", "ok")],
          ),
        ],
        nodes: ["packfileoperations", "packedfiles"],
      });
      const ts = await runFlowEngine("ts", fixture);
      const rust = await runFlowEngine("rust", fixture);
      for (const observation of [ts, rust]) {
        expect(observation.runs[0].nodes.cap.success).toBe(false);
        expect(observation.runs[0].nodes.cap.error).toBe(REFUSAL);
        expect(observation.runs[0].nodes.ok.success).toBe(true);
      }
      expect(rust.runs[0].nodes.cap).toEqual(ts.runs[0].nodes.cap);
    },
    180_000,
  );
});
