import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  getVanillaPackPathsInLoadOrder: vi.fn(),
  hasCurrentVanillaPackIndex: vi.fn(),
  saveVanillaPackFilesCache: vi.fn(),
  shouldUseVanillaPackFilesCacheWriter: vi.fn(() => true),
  ensureNativeVanillaPackFilesCache: vi.fn(),
  readPack: vi.fn(),
  appData: {
    currentGame: "wh3",
    gamesToGameFolderPaths: { wh3: { dataFolder: "C:\\game\\data" } },
    allVanillaPackNames: new Set(["data.pack", "anim.pack", "models.pack"]),
  },
}));

vi.mock("../src/utility/vanillaPackPaths", () => ({
  getVanillaPackPathsInLoadOrder: mocks.getVanillaPackPathsInLoadOrder,
}));
vi.mock("../src/appData", () => ({ default: mocks.appData }));

vi.mock("../src/vanillaPackFilesCache", () => ({
  hasCurrentVanillaPackIndex: mocks.hasCurrentVanillaPackIndex,
  saveVanillaPackFilesCache: mocks.saveVanillaPackFilesCache,
  shouldUseVanillaPackFilesCacheWriter: mocks.shouldUseVanillaPackFilesCacheWriter,
}));

vi.mock("../src/vanillaCacheNative", () => ({
  ensureNativeVanillaPackFilesCache: mocks.ensureNativeVanillaPackFilesCache,
}));

vi.mock("../src/packFileSerializer", () => ({
  readPack: mocks.readPack,
}));

import { ensureWh3AssetHostVanillaCache } from "../src/wh3AssetHostVanillaCache";

describe("WH3AssetHost vanilla cache warming", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.getVanillaPackPathsInLoadOrder.mockReturnValue([
      "C:\\game\\data\\data.pack",
      "C:\\game\\data\\anim.pack",
      "C:\\game\\data\\models.pack",
    ]);
    mocks.hasCurrentVanillaPackIndex.mockResolvedValue(false);
    mocks.readPack.mockResolvedValue({});
    mocks.saveVanillaPackFilesCache.mockResolvedValue(undefined);
    mocks.shouldUseVanillaPackFilesCacheWriter.mockReturnValue(true);
    mocks.ensureNativeVanillaPackFilesCache.mockResolvedValue({
      path: "C:\\cache\\vanilla-pack-files-cache.bin",
      result: {
        status: "written",
        path: "C:\\cache\\vanilla-pack-files-cache.bin",
        refreshed: 2,
        kept: 5,
        skipped: [],
        detail: null,
      },
    });
  });

  it("builds every missing vanilla index and flushes once before the host can consume the cache", async () => {
    mocks.hasCurrentVanillaPackIndex
      .mockResolvedValueOnce(true)
      .mockResolvedValueOnce(false)
      .mockResolvedValueOnce(false);

    const result = await ensureWh3AssetHostVanillaCache();

    expect(mocks.readPack).toHaveBeenCalledTimes(2);
    expect(mocks.readPack).toHaveBeenNthCalledWith(1, "C:\\game\\data\\anim.pack", {
      skipParsingTables: true,
      skipSorting: true,
    });
    expect(mocks.readPack).toHaveBeenNthCalledWith(2, "C:\\game\\data\\models.pack", {
      skipParsingTables: true,
      skipSorting: true,
    });
    expect(mocks.saveVanillaPackFilesCache).toHaveBeenCalledTimes(1);
    expect(result).toEqual({ totalPacks: 3, cacheHits: 1, rebuiltPacks: 2 });
  });

  it("does not reparse current cached packs", async () => {
    mocks.hasCurrentVanillaPackIndex.mockResolvedValue(true);

    const result = await ensureWh3AssetHostVanillaCache();

    expect(mocks.readPack).not.toHaveBeenCalled();
    expect(mocks.saveVanillaPackFilesCache).toHaveBeenCalledTimes(1);
    expect(result).toEqual({ totalPacks: 3, cacheHits: 3, rebuiltPacks: 0 });
  });

  it("uses one Rust ensure for the complete manifest before the host reads by path", async () => {
    mocks.shouldUseVanillaPackFilesCacheWriter.mockReturnValue(false);

    const result = await ensureWh3AssetHostVanillaCache();

    expect(mocks.ensureNativeVanillaPackFilesCache).toHaveBeenCalledWith({
      game: "wh3",
      dataFolder: "C:\\game\\data",
      packNames: ["data.pack", "anim.pack", "models.pack"],
    });
    expect(mocks.readPack).not.toHaveBeenCalled();
    expect(mocks.saveVanillaPackFilesCache).not.toHaveBeenCalled();
    expect(result).toEqual({ totalPacks: 3, cacheHits: 1, rebuiltPacks: 2 });
  });

  it("does not report failed or cancelled native ensures as cache hits", async () => {
    mocks.shouldUseVanillaPackFilesCacheWriter.mockReturnValue(false);
    mocks.ensureNativeVanillaPackFilesCache.mockResolvedValueOnce({
      path: undefined,
      result: { status: "failed", path: "", refreshed: 0, kept: 0, skipped: [], detail: "publish failed" },
    });

    await expect(ensureWh3AssetHostVanillaCache()).rejects.toThrow("publish failed");
  });
});
