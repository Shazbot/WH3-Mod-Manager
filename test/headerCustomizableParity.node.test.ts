import { createHash } from "node:crypto";
import * as fs from "node:fs/promises";
import * as path from "node:path";
import type { Dirent } from "node:fs";
import { afterEach, describe, expect, it, vi } from "vitest";

import { readPackHeader } from "../src/packFileHandler";
import { parseLoadOrderRulesFile } from "../src/utility/loadOrderRulesFile";
import { decodePackedTextBuffer } from "../src/utility/packFileViewing";
import { assertOrRegenerateGolden, verifyFixtureManifest } from "./helpers/cacheParity/manifest";
import { i32 } from "./helpers/vanillaCacheSynthetic";

const root = path.join(process.cwd(), "test/fixtures/cacheParity");
const tempRoots: string[] = [];
const indexEntry = (name: string, hashed: boolean) =>
  Buffer.concat([
    i32(0),
    ...(hashed ? [Buffer.alloc(4)] : []),
    Buffer.from([0]),
    Buffer.from(name, "utf8"),
    Buffer.from([0]),
  ]);

const makePack = async (
  name: string,
  byteMask: number,
  dependencies: Buffer,
  entries: Buffer,
  fileCount: number,
): Promise<string> => {
  const dir = await fs.mkdtemp(
    path.join(await fs.realpath(process.env.TEMP ?? process.env.TMP ?? "/tmp"), "whmm-header-parity-"),
  );
  tempRoots.push(dir);
  const file = Buffer.alloc(28);
  file.write("PFH5", 0, "ascii");
  file.writeInt32LE(byteMask, 4);
  file.writeInt32LE(dependencies.length, 12);
  file.writeInt32LE(fileCount, 16);
  file.writeInt32LE(entries.length, 20);
  const packPath = path.join(dir, name);
  await fs.writeFile(packPath, Buffer.concat([file, dependencies, entries]));
  return packPath;
};

afterEach(async () => {
  await Promise.all(tempRoots.splice(0).map((dir) => fs.rm(dir, { recursive: true, force: true })));
});

describe("S9 pack-header scan parity", () => {
  it("pins every PackHeaderData field, byte masks, dependencies and lenient partial results", async () => {
    verifyFixtureManifest(path.join(root, "manifest.json"));
    const cases: Array<{ name: string; byteMask: number; deps: Buffer; index: Buffer; count: number }> = [
      { name: "movie.pack", byteMask: 4, deps: Buffer.from("dep.pack\0\0", "utf8"), index: Buffer.alloc(0), count: 0 },
      {
        name: "hash.pack",
        byteMask: 0x40,
        deps: Buffer.alloc(0),
        index: indexEntry("campaigns\\x\\startpos.esf", true),
        count: 1,
      },
      {
        name: "combined.pack",
        byteMask: 0x44,
        deps: Buffer.from("\0dep.pack\0\0", "utf8"),
        index: Buffer.concat([
          indexEntry("campaigns/startpos.esf", true),
          indexEntry("WHMM/Load_Order.WHMM", true),
          indexEntry("whmm_patches/x.wh3patch.json", true),
          indexEntry("WHMMFlows/thing.json", true),
        ]),
        count: 4,
      },
      {
        name: "truncated.pack",
        byteMask: 0,
        deps: Buffer.alloc(0),
        index: Buffer.concat([indexEntry("campaigns/startpos.esf", false), Buffer.from([1, 2])]),
        count: 3,
      },
    ];
    const headers = [];
    for (const testCase of cases) {
      const packPath = await makePack(testCase.name, testCase.byteMask, testCase.deps, testCase.index, testCase.count);
      const { path: _path, ...header } = await readPackHeader(packPath, true);
      headers.push({ name: testCase.name, header });
    }
    const corruptPath = await fs.mkdtemp(
      path.join(await fs.realpath(process.env.TEMP ?? process.env.TMP ?? "/tmp"), "whmm-header-corrupt-"),
    );
    tempRoots.push(corruptPath);
    const shortPath = path.join(corruptPath, "short.pack");
    await fs.writeFile(shortPath, Buffer.from("PFH5\x04", "binary"));
    const { path: _path, ...corrupt } = await readPackHeader(shortPath, true);
    const result = { headers, corrupt };
    assertOrRegenerateGolden(path.join(root, "headers/synthetic/golden.json"), result);
    expect(headers[0].header).toMatchObject({ isMovie: true, dependencyPacks: ["dep.pack", ""] });
    expect(headers[1].header).toMatchObject({ isMovie: false, hasStartpos: true });
    expect(headers[2].header).toMatchObject({
      isMovie: false,
      dependencyPacks: ["", "dep.pack", ""],
      hasStartpos: true,
      hasLoadOrderRules: true,
      hasNativePatches: true,
      hasFlows: true,
      loadOrderRulesFileName: "WHMM/Load_Order.WHMM",
    });
    expect(headers[3].header.hasStartpos).toBe(true);
    expect(corrupt).toMatchObject({
      isMovie: true,
      hasStartpos: false,
      hasLoadOrderRules: false,
      hasNativePatches: false,
      hasFlows: false,
      dependencyPacks: [],
    });
  });

  it("pins UTF-8 and BOM UTF-16 load-order parsing, normalization, errors and own-pack filtering", () => {
    verifyFixtureManifest(path.join(root, "manifest.json"));
    const utf8 = Buffer.from(
      "# rules\r\nBEFORE\tmods/alpha\r\nafter  beta.pack\r\nSIDEWAYS gamma\r\nBEFORE only-one extra\r\nAFTER\tself.pack\r\nBEFORE\r\n",
      "utf8",
    );
    const utf16 = Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from("BEFORE\tmods\\delta\n", "utf16le")]);
    const result = {
      utf8: parseLoadOrderRulesFile(decodePackedTextBuffer(utf8), "folder/self"),
      utf16: parseLoadOrderRulesFile(decodePackedTextBuffer(utf16), "self.pack"),
      invalidUtf16: decodePackedTextBuffer(Buffer.from([0xff, 0xfe, 0x41])),
    };
    assertOrRegenerateGolden(path.join(root, "headers/load-order-rules/golden.json"), result);
    expect(result.utf8.errors.map(({ line }) => line)).toEqual([4, 5, 7]);
    expect(result.utf8.rules).toEqual([
      { before: "self.pack", after: "alpha.pack", sourcePackName: "self.pack", subjectPackName: "self.pack" },
      { before: "beta.pack", after: "self.pack", sourcePackName: "self.pack", subjectPackName: "self.pack" },
    ]);
    expect(result.utf16.rules[0].after).toBe("delta.pack");
  });
});

const directPacks = async (directory: string): Promise<string[]> => {
  let entries: Dirent<string>[];
  try {
    entries = await fs.readdir(directory, { withFileTypes: true, encoding: "utf8" });
  } catch {
    return [];
  }
  return entries
    .filter((entry) => entry.isFile() && entry.name.toLowerCase().endsWith(".pack"))
    .map((entry) => path.join(directory, entry.name));
};

const workshopPacks = async (directory: string): Promise<string[]> => {
  let folders: Dirent<string>[];
  try {
    folders = await fs.readdir(directory, { withFileTypes: true, encoding: "utf8" });
  } catch {
    return [];
  }
  const packs = await Promise.all(
    folders.filter((folder) => folder.isDirectory()).map((folder) => directPacks(path.join(directory, folder.name))),
  );
  return packs.flat().sort((first, second) => {
    const a = first.replaceAll("\\", "/").toLowerCase();
    const b = second.replaceAll("\\", "/").toLowerCase();
    return a < b ? -1 : a > b ? 1 : 0;
  });
};

const withConcurrency = async <T, R>(values: T[], concurrency: number, run: (value: T) => Promise<R>): Promise<R[]> => {
  const output = new Array<R>(values.length);
  let next = 0;
  await Promise.all(
    Array.from({ length: Math.min(concurrency, values.length) }, async () => {
      while (next < values.length) {
        const index = next++;
        output[index] = await run(values[index]);
      }
    }),
  );
  return output;
};

const sha256Json = (value: unknown) => createHash("sha256").update(JSON.stringify(value)).digest("hex");

const snapshotDirectory = async (
  directory: string,
): Promise<Array<{ name: string; size: number; mtimeMs: number; isDirectory: boolean }>> => {
  const snapshot: Array<{ name: string; size: number; mtimeMs: number; isDirectory: boolean }> = [];
  let entries: Dirent<string>[];
  try {
    entries = await fs.readdir(directory, { withFileTypes: true, encoding: "utf8" });
  } catch {
    return snapshot;
  }
  for (const entry of entries) {
    const stat = await fs.stat(path.join(directory, entry.name));
    snapshot.push({ name: entry.name, size: stat.size, mtimeMs: stat.mtimeMs, isDirectory: entry.isDirectory() });
  }
  return snapshot.sort((a, b) => a.name.localeCompare(b.name));
};

const realCorpusEnabled = process.env.WHMM_CACHE_PARITY_REAL === "1";

it("opt-in read-only header scan of installed data, Workshop, and modding packs", async (context) => {
  if (!realCorpusEnabled) {
    context.skip("Set WHMM_CACHE_PARITY_REAL=1 to scan the installed WH3 mod corpus read-only.");
    return;
  }
  const roots = [
    {
      name: "data",
      path:
        process.env.WHMM_CACHE_PARITY_GAME_DATA ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data",
    },
    {
      name: "workshop",
      path: process.env.WHMM_CACHE_PARITY_WORKSHOP ?? "K:\\SteamLibrary\\steamapps\\workshop\\content\\1142710",
    },
    {
      name: "modding",
      path:
        process.env.WHMM_CACHE_PARITY_MODDING ??
        path.join(
          process.env.WHMM_CACHE_PARITY_GAME_DATA ??
            "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data",
          "modding",
        ),
    },
  ];
  const userData = path.join(process.env.APPDATA ?? "", "wh3mm");
  for (const { name, path: directory } of roots) {
    try {
      await fs.readdir(directory);
    } catch (error) {
      context.skip(
        `Cannot capture read-only ${name} inventory at ${directory}: ${error instanceof Error ? error.message : String(error)}`,
      );
      return;
    }
  }
  const listInputs = async (name: string, directory: string) => {
    const inputs = name === "workshop" ? await workshopPacks(directory) : await directPacks(directory);
    return Promise.all(
      inputs.map(async (packPath) => {
        const stat = await fs.stat(packPath);
        return {
          path: `${name}/${path.relative(directory, packPath).replaceAll("\\", "/")}`,
          size: stat.size,
          mtimeMs: stat.mtimeMs,
        };
      }),
    );
  };
  const before = {
    roots: await Promise.all(
      roots.map(async ({ name, path: directory }) => ({ name, entries: await snapshotDirectory(directory) })),
    ),
    inputs: (await Promise.all(roots.map(({ name, path: directory }) => listInputs(name, directory))))
      .flat()
      .sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0)),
    userData: await snapshotDirectory(userData),
  };
  try {
    const results: Array<{
      root: string;
      inputCount: number;
      skippedChangedInputs: string[];
      records: Array<{
        path: string;
        size: number;
        mtimeMs: number;
        header: Omit<Awaited<ReturnType<typeof readPackHeader>>, "path">;
        headerSha256: string;
      }>;
    }> = [];
    for (const { name, path: directory } of roots) {
      const inputs = (name === "workshop" ? await workshopPacks(directory) : await directPacks(directory)).sort(
        (first, second) => {
          const a = first.replaceAll("\\", "/").toLowerCase();
          const b = second.replaceAll("\\", "/").toLowerCase();
          return a < b ? -1 : a > b ? 1 : 0;
        },
      );
      const scanned = await withConcurrency(inputs, 4, async (packPath) => {
        const relativePath = `${name}/${path.relative(directory, packPath).replaceAll("\\", "/")}`;
        try {
          const statBefore = await fs.stat(packPath);
          const header = await readPackHeader(packPath, true);
          const statAfter = await fs.stat(packPath);
          if (statBefore.size !== statAfter.size || statBefore.mtimeMs !== statAfter.mtimeMs) {
            return { skippedPath: relativePath };
          }
          const { path: _path, ...normalizedHeader } = header;
          return {
            record: {
              path: relativePath,
              size: statAfter.size,
              mtimeMs: statAfter.mtimeMs,
              header: normalizedHeader,
              headerSha256: sha256Json(normalizedHeader),
            },
          };
        } catch {
          return { skippedPath: relativePath };
        }
      });
      results.push({
        root: name,
        inputCount: inputs.length,
        skippedChangedInputs: scanned.flatMap((entry) =>
          "skippedPath" in entry && typeof entry.skippedPath === "string" ? [entry.skippedPath] : [],
        ),
        records: scanned.flatMap((entry) => ("record" in entry && entry.record ? [entry.record] : [])),
      });
    }
    const goldenPath = path.join(root, "headers/real-corpus/golden.json");
    if (process.env.WHMM_WRITE_CACHE_GOLDENS === "1") {
      assertOrRegenerateGolden(goldenPath, results);
    } else {
      verifyFixtureManifest(path.join(root, "manifest.json"));
      const baseline = JSON.parse(await fs.readFile(goldenPath, "utf8")) as typeof results;
      for (const currentRoot of results) {
        const oldRoot = baseline.find(({ root: oldName }) => oldName === currentRoot.root);
        const oldByPath = new Map(oldRoot?.records.map((record) => [record.path, record]) ?? []);
        const currentByPath = new Map(currentRoot.records.map((record) => [record.path, record]));
        const changed = new Set(currentRoot.skippedChangedInputs);
        const added: string[] = [];
        const missing: string[] = [];
        for (const current of currentRoot.records) {
          const old = oldByPath.get(current.path);
          if (!old) {
            added.push(current.path);
          } else if (old.size !== current.size || old.mtimeMs !== current.mtimeMs) {
            changed.add(current.path);
          } else {
            expect(current.headerSha256, current.path).toBe(old.headerSha256);
            expect(current.header, current.path).toEqual(old.header);
          }
        }
        for (const old of oldRoot?.records ?? []) {
          if (!currentByPath.has(old.path) && !changed.has(old.path)) missing.push(old.path);
        }
        console.info(
          `Header corpus ${currentRoot.root}: ${JSON.stringify({ changed: [...changed].sort(), added: added.sort(), missing: missing.sort() })}`,
        );
      }
    }
  } finally {
    const after = {
      roots: await Promise.all(
        roots.map(async ({ name, path: directory }) => ({ name, entries: await snapshotDirectory(directory) })),
      ),
      inputs: (await Promise.all(roots.map(({ name, path: directory }) => listInputs(name, directory))))
        .flat()
        .sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0)),
      userData: await snapshotDirectory(userData),
    };
    console.info(
      `Read-only header corpus inventories before/after: ${JSON.stringify({
        rootEntryCounts: before.roots.map(({ name, entries }) => ({ name, count: entries.length })),
        packInputCount: before.inputs.length,
        userDataEntryCount: before.userData.length,
        inventorySha256: sha256Json(before),
        unchanged: JSON.stringify(after) === JSON.stringify(before),
      })}`,
    );
    expect(after).toEqual(before);
  }
});
