import fs from "node:fs";
import { mkdtemp, readFile, rm, stat, utimes, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { PackHeader } from "../src/packFileTypes";
import {
  decodeVanillaPackFilesCache,
  decodeVanillaPackFilesCacheRecord,
  encodeVanillaPackFilesCache,
  indexVanillaPackFilesCache,
  type VanillaPackFilesCache,
} from "../src/vanillaPackFilesCacheFormat";
import { assertOrRegenerateGolden, verifyFixtureManifest } from "./helpers/cacheParity/manifest";
import writerInput from "./fixtures/cacheParity/wvfc/writer-merge/input.json";

import { asWritable } from "./helpers/writableAppData";
const electronState = vi.hoisted(() => ({
  userDataPath: "",
  decompressCount: 0,
  decompressGate: undefined as Promise<void> | undefined,
  onDecompressStart: undefined as (() => void) | undefined,
  nativeEnabled: false,
}));

vi.mock("electron", () => ({
  app: {
    getPath: vi.fn(() => electronState.userDataPath),
  },
  shell: {},
}));

vi.mock("../src/native/zstd", () => ({
  compress: async (value: Uint8Array) => value,
  decompress: async (value: Uint8Array) => {
    electronState.decompressCount++;
    electronState.onDecompressStart?.();
    if (electronState.decompressGate) await electronState.decompressGate;
    return value;
  },
}));
vi.mock("../src/native/loader", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../src/native/loader")>();
  return { ...actual, getNativeBinding: () => (electronState.nativeEnabled ? {} : undefined) };
});

describe("vanilla pack files cache", () => {
  let cacheApi: typeof import("../src/vanillaPackFilesCache");
  let appData: typeof import("../src/appData").default;
  let originalDataFolder: string | undefined;
  let originalVanillaPackNames: Set<string>;
  let root = "";

  beforeEach(async () => {
    vi.resetModules();
    appData = (await import("../src/appData")).default;
    originalDataFolder = appData.gamesToGameFolderPaths.wh3?.dataFolder;
    originalVanillaPackNames = appData.allVanillaPackNames;
    cacheApi = await import("../src/vanillaPackFilesCache");
    electronState.decompressCount = 0;
    electronState.nativeEnabled = false;
    electronState.decompressGate = undefined;
    electronState.onDecompressStart = undefined;
    root = await mkdtemp(path.join(tmpdir(), "whmm-vanilla-files-cache-"));
    electronState.userDataPath = root;
    appData.gamesToGameFolderPaths.wh3.dataFolder = root;
    asWritable(appData).allVanillaPackNames = new Set(["vanilla.pack", "new-vanilla.pack", "stale.pack"]);
  });

  afterEach(async () => {
    await cacheApi.saveVanillaPackFilesCache();
    electronState.decompressGate = undefined;
    electronState.onDecompressStart = undefined;
    const wh3FolderPaths = appData.gamesToGameFolderPaths.wh3;
    if (wh3FolderPaths) {
      if (originalDataFolder === undefined) delete wh3FolderPaths.dataFolder;
      else wh3FolderPaths.dataFolder = originalDataFolder;
    }
    asWritable(appData).allVanillaPackNames = originalVanillaPackNames;
    if (root) await rm(root, { recursive: true, force: true });
    electronState.userDataPath = "";
    electronState.nativeEnabled = false;
  });

  const expandedEntry = (size: number, lastChangedLocal: number, name: string) => ({
    size,
    lastChangedLocal,
    packedFiles: [{ name, file_size: 12, start_pos: 36, is_compressed: false }],
    packHeader: {
      header: Buffer.from("PFH5"),
      byteMask: 0x41,
      refFileCount: 0,
      pack_file_index_size: 0,
      pack_file_count: 1,
      header_buffer: Buffer.alloc(4),
    },
    dependencyPacks: ["dependency.pack"],
  });

  const writeCache = async (cache: VanillaPackFilesCache): Promise<Buffer> => {
    const bytes = encodeVanillaPackFilesCache(cache);
    await writeFile(path.join(root, "vanilla-pack-files-cache.bin"), bytes);
    return bytes;
  };

  it("loads and memoizes only requested records while sharing decompression with metadata reads", async () => {
    const packPath = path.join(root, "vanilla.pack");
    const stalePath = path.join(root, "stale.pack");
    await writeFile(packPath, Buffer.from("vanilla"));
    await writeFile(stalePath, Buffer.from("stale"));
    const packStats = await stat(packPath);
    const staleStats = await stat(stalePath);
    await writeCache({
      version: 4,
      entries: {
        [packPath.toLowerCase()]: expandedEntry(packStats.size, packStats.mtimeMs, "case-alias.anim"),
        [packPath]: expandedEntry(packStats.size, packStats.mtimeMs, "animations\\stand_idle.anim"),
        [stalePath]: expandedEntry(staleStats.size + 1, staleStats.mtimeMs, "stale.anim"),
      },
    });

    const windowsVariant = packPath.replaceAll("\\", "/").toUpperCase();
    // Exercise cache-key aliases even on a case-sensitive filesystem.
    const originalStat = fs.promises.stat.bind(fs.promises);
    vi.spyOn(fs.promises, "stat").mockImplementation((file, ...args) =>
      originalStat(file === windowsVariant ? packPath : file, ...args),
    );
    const [hasIndex, first, second, staleEntry] = await Promise.all([
      cacheApi.hasCurrentVanillaPackIndex(packPath),
      cacheApi.getCurrentVanillaPackIndex(windowsVariant),
      cacheApi.getCurrentVanillaPackIndex(packPath),
      cacheApi.getCurrentVanillaPackFilesCacheEntry(stalePath),
    ]);

    expect(hasIndex).toBe(true);
    expect(first?.packedFiles[0]?.name).toBe("case-alias.anim");
    expect(second?.packedFiles[0]?.name).toBe("animations\\stand_idle.anim");
    expect(second?.dependencyPacks).toEqual(["dependency.pack"]);
    expect(staleEntry).toBeUndefined();
    expect(electronState.decompressCount).toBe(1);

    second!.packedFiles[0]!.name = "changed.anim";
    second!.packHeader.byteMask = 0;
    second!.dependencyPacks.push("changed.pack");
    const defensiveCopy = await cacheApi.getCurrentVanillaPackIndex(packPath);
    expect(defensiveCopy).toMatchObject({
      packedFiles: [{ name: "animations\\stand_idle.anim" }],
      packHeader: { byteMask: 0x41 },
      dependencyPacks: ["dependency.pack"],
    });

    // A save with no mutation is intentionally a no-op and keeps the lazy view.
    await cacheApi.saveVanillaPackFilesCache();
    expect(electronState.decompressCount).toBe(1);
  });

  it("reloads the lazy TS view after Rust atomically replaces WVFC", async () => {
    const packPath = path.join(root, "vanilla.pack");
    await writeFile(packPath, Buffer.from("vanilla"));
    const packStats = await stat(packPath);
    await writeCache({
      version: 4,
      entries: { [packPath]: expandedEntry(packStats.size, packStats.mtimeMs, "before-rust.anim") },
    });

    await expect(cacheApi.getCurrentVanillaPackIndex(packPath)).resolves.toMatchObject({
      packedFiles: [{ name: "before-rust.anim" }],
    });
    const cacheFile = path.join(root, "vanilla-pack-files-cache.bin");
    const replacement = encodeVanillaPackFilesCache({
      version: 4,
      entries: { [packPath]: expandedEntry(packStats.size, packStats.mtimeMs, "after-rust.anim") },
    });
    await writeFile(cacheFile, replacement);
    const changedTime = new Date(Date.now() + 10_000);
    await utimes(cacheFile, changedTime, changedTime);
    electronState.nativeEnabled = true;

    await expect(cacheApi.getCurrentVanillaPackIndex(packPath)).resolves.toMatchObject({
      packedFiles: [{ name: "after-rust.anim" }],
    });
    await cacheApi.saveVanillaPackFilesCache();
    expect(await readFile(cacheFile)).toEqual(replacement);
  });

  it("rejects a malformed legacy names-only record without affecting valid vanilla records", async () => {
    const goodPath = path.join(root, "vanilla.pack");
    const badPath = path.join(root, "mod.pack");
    await writeFile(goodPath, Buffer.from("vanilla"));
    await writeFile(badPath, Buffer.from("mod"));
    const goodStats = await stat(goodPath);
    const badStats = await stat(badPath);
    const bytes = await writeCache({
      version: 4,
      entries: {
        [goodPath]: expandedEntry(goodStats.size, goodStats.mtimeMs, "good.anim"),
        [badPath]: { size: badStats.size, lastChangedLocal: badStats.mtimeMs, packedFileNames: ["broken.bin"] },
      },
    });
    const badRecord = indexVanillaPackFilesCache(bytes)!.get(badPath)!;
    const suffixLengthOffset = badRecord.dataOffset + 4 + Buffer.byteLength(badPath, "utf8") + 8 + 8 + 4 + 4;
    bytes.writeUInt32LE(0xffffffff, suffixLengthOffset);
    await writeFile(path.join(root, "vanilla-pack-files-cache.bin"), bytes);

    await expect(cacheApi.getCurrentVanillaPackFilesCacheEntry(goodPath)).resolves.toMatchObject({
      packedFiles: [{ name: "good.anim" }],
    });
    expect(decodeVanillaPackFilesCacheRecord(bytes, badRecord)).toBeUndefined();
    expect(decodeVanillaPackFilesCache(bytes)).toBeUndefined();
    expect(electronState.decompressCount).toBe(1);
  });

  it("keeps legacy names-only and foreign-game rows when a vanilla mutation rewrites the shared cache", async () => {
    verifyFixtureManifest(path.join(process.cwd(), "test/fixtures/cacheParity/manifest.json"));
    const existingPath = path.join(root, writerInput.currentVanilla);
    const newVanillaPath = path.join(root, writerInput.newVanilla);
    const existingModPath = path.join(root, writerInput.legacyNamesOnly);
    const otherGamePath = path.join(root, ...writerInput.otherGameRecord);
    await fs.promises.mkdir(path.dirname(otherGamePath), { recursive: true });
    await Promise.all(
      [existingPath, newVanillaPath, existingModPath, otherGamePath].map((packPath) =>
        writeFile(packPath, Buffer.from(path.basename(packPath))),
      ),
    );
    const fixedTime = new Date(writerInput.mtimeSeconds * 1000);
    await Promise.all(
      [existingPath, newVanillaPath, existingModPath, otherGamePath].map((packPath) =>
        utimes(packPath, fixedTime, fixedTime),
      ),
    );
    const existingStats = await stat(existingPath);
    const newVanillaStats = await stat(newVanillaPath);
    const existingModStats = await stat(existingModPath);
    const otherGameStats = await stat(otherGamePath);
    await writeCache({
      version: 4,
      entries: {
        [existingPath]: expandedEntry(existingStats.size, existingStats.mtimeMs, "existing.anim"),
        [otherGamePath]: expandedEntry(otherGameStats.size, otherGameStats.mtimeMs, "foreign.anim"),
        [existingModPath]: {
          size: existingModStats.size,
          lastChangedLocal: existingModStats.mtimeMs,
          packedFileNames: ["existing.bin"],
        },
      },
    });

    const vanillaCachePath = path.join(root, "vanilla-pack-files-cache.bin");

    const packHeader: PackHeader = {
      header: Buffer.from("PFH5"),
      byteMask: 0x41,
      refFileCount: 0,
      pack_file_index_size: 0,
      pack_file_count: 1,
      header_buffer: Buffer.alloc(4),
    };
    cacheApi.rememberVanillaPackIndex(
      newVanillaPath,
      newVanillaStats.size,
      newVanillaStats.mtimeMs,
      writerInput.newVanillaFiles,
      packHeader,
      [],
    );
    cacheApi.releasePackFileCachesAfterLaunch();
    await cacheApi.saveVanillaPackFilesCache();

    const full = await cacheApi.loadVanillaPackFilesCache();
    expect(Object.keys(full.entries).sort()).toEqual(
      [existingPath, otherGamePath, existingModPath, newVanillaPath].map((value) => path.resolve(value)).sort(),
    );
    expect(full.entries[existingPath]).toMatchObject({ packedFiles: [{ name: "existing.anim" }] });
    expect(full.entries[otherGamePath]).toMatchObject({ packedFiles: [{ name: "foreign.anim" }] });
    expect(full.entries[existingModPath]).toMatchObject({ packedFileNames: ["existing.bin"] });
    expect(full.entries[newVanillaPath]).toMatchObject({ packedFiles: [{ name: "new.anim" }] });
    expect(electronState.decompressCount).toBe(1);

    const written = decodeVanillaPackFilesCache(await readFile(vanillaCachePath));
    expect(Object.keys(written?.entries ?? {}).sort()).toEqual(Object.keys(full.entries).sort());
    const records = Object.entries(written?.entries ?? {})
      .map(([packPath, entry]) => {
        const relativePath = path.relative(root, packPath).replaceAll("\\", "/");
        if (entry.packHeader && entry.packedFiles) {
          return {
            path: relativePath,
            kind: "expanded",
            size: entry.size,
            lastChangedLocal: entry.lastChangedLocal,
            dependencyPacks: entry.dependencyPacks,
            packedFiles: entry.packedFiles.map((packedFile) => ({
              name: packedFile.name,
              file_size: packedFile.file_size,
              start_pos: packedFile.start_pos,
              is_compressed: packedFile.is_compressed,
            })),
          };
        }
        return {
          path: relativePath,
          kind: "namesOnly",
          size: entry.size,
          lastChangedLocal: entry.lastChangedLocal,
          packedFileNames: entry.packedFileNames,
        };
      })
      .sort((a, b) => a.path.localeCompare(b.path));
    assertOrRegenerateGolden(path.join(process.cwd(), "test/fixtures/cacheParity/wvfc/writer-merge/golden.json"), {
      records,
    });
    expect(electronState.decompressCount).toBe(1);
  });
});
