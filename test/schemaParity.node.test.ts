import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as zlib from "node:zlib";

import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  clearSchemaCache,
  gameToDBFieldsThatReference,
  gameToDBFieldsReferencedBy,
  gameToReferences,
  getDBFieldsReferencedByForGame,
  getReferencesForGame,
  getSchemaForGame,
  getSchemaFilePath,
  initializeAllSchemaForGame,
  gameToTablesWithNumericIds,
} from "../src/schema";
import { assertOrRegenerateGolden, verifyFixtureManifest } from "./helpers/cacheParity/manifest";
import { tsDeepCloneReferences } from "./helpers/cacheParity/deepCloneRequest";
import { writableAppData } from "./helpers/writableAppData";

vi.mock("../src/native/zstd", () => ({
  decompress: async (bytes: Buffer) => zlib.zstdDecompressSync(bytes),
}));

const root = path.join(process.cwd(), "test/fixtures/cacheParity");
const schemaInput = JSON.parse(fs.readFileSync(path.join(root, "schema/renderer/input.json"), "utf8")) as {
  games: Array<"wh3" | "wh2">;
  sampleTables: Record<string, string[]>;
  deepCloneSampleTables: string[];
};
const hashJson = (value: unknown) => createHash("sha256").update(JSON.stringify(value)).digest("hex");

describe("S9 schema and deep-clone parity fixtures", () => {
  beforeEach(() => {
    verifyFixtureManifest(path.join(root, "manifest.json"));
    clearSchemaCache();
  });

  it("pins renderer version maps and the three setDBNameToDBVersions push arguments", async () => {
    const games = {} as Record<string, unknown>;
    for (const game of schemaInput.games) {
      await initializeAllSchemaForGame(game);
      const versions = await getSchemaForGame(game);
      const references = await getReferencesForGame(game);
      const reverse = await getDBFieldsReferencedByForGame(game);
      const samples = Object.fromEntries(
        schemaInput.sampleTables[game].map((table) => [
          table,
          (versions[table] ?? []).map((version) => ({
            version: version.version,
            fieldCount: version.fields.length,
            fields: version.fields
              .slice(0, 5)
              .map(({ name, field_type, is_reference }) => ({ name, field_type, is_reference })),
            references: version.fields
              .filter((field) => field.is_reference)
              .map(({ name, is_reference }) => ({ name, is_reference })),
          })),
        ]),
      );
      games[game] = {
        versionMap: { sha256: hashJson(versions), tableCount: Object.keys(versions).length },
        samples,
        push: {
          versions: { sha256: hashJson(versions), tableCount: Object.keys(versions).length },
          thatReference: {
            sha256: hashJson(gameToDBFieldsThatReference[game]),
            samples: Object.fromEntries(
              schemaInput.sampleTables[game].map((table) => [table, gameToDBFieldsThatReference[game][table] ?? null]),
            ),
          },
          references: {
            sha256: hashJson(references),
            samples: Object.fromEntries(
              schemaInput.deepCloneSampleTables.map((table) => [table, references[table] ?? null]),
            ),
          },
        },
        reverseReferences: {
          sha256: hashJson(reverse),
          samples: Object.fromEntries(
            schemaInput.deepCloneSampleTables.map((table) => [table, gameToDBFieldsReferencedBy[game][table] ?? null]),
          ),
        },
      };
    }
    assertOrRegenerateGolden(path.join(root, "schema/renderer/golden.json"), games);
  });

  it("pins the exact TypeScript Deep Clone request object in key order", async () => {
    await initializeAllSchemaForGame("wh3");
    const priorGame = (await import("../src/appData")).default.currentGame;
    ((await import("../src/appData")).default as unknown as { currentGame: string }).currentGame = "wh3";
    try {
      const request = await tsDeepCloneReferences("wh3");
      const rust = {
        referencedColumnsByTable: {
          sha256: hashJson(request.referencedColumnsByTable),
          count: Object.keys(request.referencedColumnsByTable).length,
        },
        reverseReferencesByTable: {
          sha256: hashJson(request.reverseReferencesByTable),
          count: Object.keys(request.reverseReferencesByTable).length,
        },
        numericIdFieldByTable: {
          sha256: hashJson(request.numericIdFieldByTable),
          count: Object.keys(request.numericIdFieldByTable).length,
        },
      };
      assertOrRegenerateGolden(path.join(root, "schema/deep-clone/golden.json"), {
        request: JSON.parse(JSON.stringify(request)),
        hashes: rust,
        rustGap:
          "whmm-backend RefGraph remains crate-private and does not expose the TS request shape; parity against Rust cannot be asserted without a test seam.",
      });
      expect(Object.keys(request)).toEqual([
        "referencedColumnsByTable",
        "reverseReferencesByTable",
        "numericIdFieldByTable",
      ]);
      expect(request.numericIdFieldByTable).toEqual(gameToTablesWithNumericIds.wh3);
    } finally {
      ((await import("../src/appData")).default as unknown as { currentGame: string }).currentGame = priorGame;
    }
  });

  it("matches the TS default-version hash and checks the bundled schema used by Rust flow key v17", async () => {
    const defaultVersions = JSON.parse(fs.readFileSync(path.join(root, "default-versions/store/golden.json"), "utf8"))
      .versions as Record<string, number>;
    const flowInput = JSON.parse(fs.readFileSync(path.join(root, "flow-key/input.json"), "utf8")) as {
      bundledSchema: { path: string; size: number; sha256: string };
    };
    const rustGolden = JSON.parse(fs.readFileSync(path.join(root, "flow-key/golden.json"), "utf8")) as {
      defaultTableVersionsHash: string;
      schema: { path: string; size: number; mtimeMs: number };
    };
    const sortObjects = (value: unknown): unknown => {
      if (Array.isArray(value)) return value.map(sortObjects);
      if (value && typeof value === "object") {
        return Object.fromEntries(
          Object.entries(value)
            .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
            .map(([key, entry]) => [key, sortObjects(entry)]),
        );
      }
      return value;
    };
    const schemaPath = getSchemaFilePath("wh3");
    const schemaFixture = path.join(root, "flow-key/schema-stamp.bin");
    const temporaryRoot = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-schema-stamp-"));
    const temporarySchema = path.join(temporaryRoot, "schema-stamp.bin");
    try {
      fs.copyFileSync(schemaFixture, temporarySchema);
      fs.utimesSync(temporarySchema, new Date(1_700_000_000_000), new Date(1_700_000_000_000));
      const fixtureStat = fs.statSync(temporarySchema);
      expect(
        createHash("sha256")
          .update(JSON.stringify(sortObjects(defaultVersions)))
          .digest("hex"),
      ).toBe(rustGolden.defaultTableVersionsHash);
      const schemaHash = (filePath: string) => createHash("sha256").update(fs.readFileSync(filePath)).digest("hex");
      expect({
        path: "fixture/schema-stamp.bin",
        size: fixtureStat.size,
        mtimeMs: fixtureStat.mtimeMs,
      }).toEqual(rustGolden.schema);
      expect({
        path: path.relative(process.cwd(), schemaPath).replaceAll("\\", "/"),
        size: fs.statSync(schemaPath).size,
        sha256: schemaHash(schemaPath),
      }).toEqual(flowInput.bundledSchema);
    } finally {
      fs.rmSync(temporaryRoot, { recursive: true, force: true });
    }
  });
});
