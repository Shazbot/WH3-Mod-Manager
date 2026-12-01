import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  VISUALS_CACHE_DIR,
  clearVisualsMemoryCache,
  createEmptyVisualsDataCache,
  getCurrentVisualsModSegment,
  getCurrentVisualsPackCacheEntry,
  getOrCreateVisualsModSegment,
  getOrCreateVisualsPackCacheEntry,
  getVisualsFilesFromNames,
  loadVisualsModSegments,
  loadVanillaVisualsCache,
  mergeVisualsFileContributions,
  pruneVisualsModSegments,
  saveVisualsModSegments,
  saveVanillaVisualsCache,
  visualsModSegmentKey,
  type VisualsModSegments,
} from "../src/visuals/cache";

vi.mock("../src/native/zstd", () => ({
  compress: async (input: Buffer) => input,
  decompress: async (input: Buffer) => input,
}));

const temporaryDirectories: string[] = [];

afterEach(async () => {
  clearVisualsMemoryCache();
  await Promise.all(
    temporaryDirectories.splice(0).map((directory) => fs.promises.rm(directory, { recursive: true, force: true })),
  );
});

describe("Visuals data cache", () => {
  it("stores vanilla and mod halves separately and round-trips both", async () => {
    const directory = await fs.promises.mkdtemp(path.join(os.tmpdir(), "whmm-visuals-"));
    temporaryDirectories.push(directory);
    const vanilla = createEmptyVisualsDataCache();
    const vanillaIdentity = { packPath: "/game/data/db.pack", size: 100, mtimeMs: 10 };
    const vanillaEntry = getOrCreateVisualsPackCacheEntry(vanilla, vanillaIdentity);
    vanillaEntry.files = [{ path: "models\\vanilla.wsmodel", ext: "wsmodel" }];
    const signatureInputs = {
      feature: 1,
      game: "wh3",
      schema: "schema-a",
      identities: [["/game/data/db.pack", 100, 10]] as Array<readonly [string, number, number]>,
    };
    const modIdentity = { packPath: "/mods/example.pack", size: 200, mtimeMs: 20 };
    const modSegments: VisualsModSegments = {};
    const modSegment = getOrCreateVisualsModSegment(modSegments, modIdentity);
    modSegment.lastUsedMs = 1;
    modSegment.files = [{ path: "models\\example.wsmodel", ext: "wsmodel" }];

    await saveVanillaVisualsCache(directory, "sig-a", vanilla, signatureInputs);
    const vanillaPath = path.join(directory, VISUALS_CACHE_DIR, "vanilla.bin");
    const vanillaBefore = await fs.promises.readFile(vanillaPath);
    await saveVisualsModSegments(directory, modSegments);
    clearVisualsMemoryCache();

    const restoredVanilla = await loadVanillaVisualsCache(directory, "sig-a", signatureInputs);
    const restoredMods = await loadVisualsModSegments(directory);
    expect(restoredVanilla?.entries[visualsModSegmentKey(vanillaIdentity.packPath)]?.files).toEqual(vanillaEntry.files);
    expect(restoredMods[visualsModSegmentKey(modIdentity.packPath)]?.files).toEqual(modSegment.files);

    restoredMods[visualsModSegmentKey(modIdentity.packPath)].files = [
      { path: "models\\changed.wsmodel", ext: "wsmodel" },
    ];
    await saveVisualsModSegments(directory, restoredMods);
    expect(await fs.promises.readFile(vanillaPath)).toEqual(vanillaBefore);
  });

  it("reuses an unchanged pack and discards its file list when its disk identity changes", () => {
    const cache = createEmptyVisualsDataCache();
    const originalIdentity = { packPath: "/mods/example.pack", size: 100, mtimeMs: 10 };
    const entry = getOrCreateVisualsPackCacheEntry(cache, originalIdentity);
    entry.files = [{ path: "models\\one.wsmodel", ext: "wsmodel" }];

    expect(getCurrentVisualsPackCacheEntry(cache, { ...originalIdentity })).toBe(entry);
    expect(getCurrentVisualsPackCacheEntry(cache, { ...originalIdentity, mtimeMs: 11 })).toBeUndefined();

    const replacement = getOrCreateVisualsPackCacheEntry(cache, {
      ...originalIdentity,
      mtimeMs: 11,
    });
    expect(replacement).not.toBe(entry);
    expect(replacement.files).toBeUndefined();
  });

  it("indexes only Visuals paths and lets higher-priority packs override path casing", () => {
    const vanilla = getVisualsFilesFromNames([
      "variantmeshes\\unit.variantmeshdefinition",
      "models\\unit.rigid_model_v2",
      "materials\\unit.xml.material",
      "textures\\unit.dds",
    ]);
    const mod = getVisualsFilesFromNames(["VariantMeshes\\UNIT.variantmeshdefinition", "models\\unit.wsmodel"]);

    expect(mergeVisualsFileContributions([vanilla, mod])).toEqual([
      { path: "materials\\unit.xml.material", ext: "xml.material" },
      { path: "models\\unit.rigid_model_v2", ext: "rigid_model_v2" },
      { path: "models\\unit.wsmodel", ext: "wsmodel" },
      { path: "textures\\unit.dds", ext: "dds" },
      { path: "VariantMeshes\\UNIT.variantmeshdefinition", ext: "variantmeshdefinition" },
    ]);
  });

  it("keeps mod entries independent and prunes the least recently used segments", () => {
    const segments: VisualsModSegments = {};
    const originalIdentity = { packPath: "/mods/example.pack", size: 100, mtimeMs: 10 };
    const original = getOrCreateVisualsModSegment(segments, originalIdentity);
    original.lastUsedMs = 1;
    original.files = [{ path: "models\\one.wsmodel", ext: "wsmodel" }];

    expect(getCurrentVisualsModSegment(segments, { ...originalIdentity })).toBe(original);
    const replacement = getOrCreateVisualsModSegment(segments, { ...originalIdentity, mtimeMs: 11 });
    expect(replacement).not.toBe(original);
    expect(replacement.files).toBeUndefined();

    for (let index = 0; index < 100; index += 1) {
      const segment = getOrCreateVisualsModSegment(segments, {
        packPath: `/mods/other-${index}.pack`,
        size: index,
        mtimeMs: index,
      });
      segment.lastUsedMs = index + 2;
    }
    const pruned = pruneVisualsModSegments(segments);

    expect(Object.keys(pruned)).toHaveLength(100);
    expect(pruned[visualsModSegmentKey(originalIdentity.packPath)]).toBeUndefined();
    expect(pruned[visualsModSegmentKey("/mods/other-99.pack")]).toBeDefined();
  });
});
