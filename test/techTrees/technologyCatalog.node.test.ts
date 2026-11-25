import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { clearTechnologyCatalogCache, loadTechnologyCatalog } from "../../src/components/techTrees/technologyCatalog";

const catalog = { allTechnologies: [], allTechnologyIcons: [], allEffects: [] } as TechnologyCatalog;

describe("technology catalog cache", () => {
  const getTechnologyCatalog = vi.fn();
  beforeEach(() => {
    getTechnologyCatalog.mockReset();
    (globalThis as { window?: unknown }).window = { api: { getTechnologyCatalog } };
    clearTechnologyCatalogCache();
  });
  afterEach(() => {
    delete (globalThis as { window?: unknown }).window;
  });

  it("fetches once per key and shares the in-flight request", async () => {
    getTechnologyCatalog.mockResolvedValue(catalog);
    const key = "model-1";
    const [first, second] = await Promise.all([loadTechnologyCatalog(key), loadTechnologyCatalog(key)]);
    expect(first).toBe(catalog);
    expect(second).toBe(catalog);
    await loadTechnologyCatalog(key);
    expect(getTechnologyCatalog).toHaveBeenCalledTimes(1);
  });

  it("fetches again for another model key, and after a clear", async () => {
    getTechnologyCatalog.mockResolvedValue(catalog);
    await loadTechnologyCatalog("model-1");
    await loadTechnologyCatalog("model-2");
    await loadTechnologyCatalog("model-3");
    expect(getTechnologyCatalog).toHaveBeenCalledTimes(3);
    clearTechnologyCatalogCache();
    await loadTechnologyCatalog("model-3");
    expect(getTechnologyCatalog).toHaveBeenCalledTimes(4);
  });

  it("does not fetch without a model", async () => {
    expect(await loadTechnologyCatalog(undefined)).toBeUndefined();
    expect(getTechnologyCatalog).not.toHaveBeenCalled();
  });

  it("does not remember a missing or failed catalog", async () => {
    const key = "model-1";
    getTechnologyCatalog.mockResolvedValueOnce(undefined);
    expect(await loadTechnologyCatalog(key)).toBeUndefined();
    getTechnologyCatalog.mockRejectedValueOnce(new Error("boom"));
    await expect(loadTechnologyCatalog(key)).rejects.toThrow("boom");
    getTechnologyCatalog.mockResolvedValueOnce(catalog);
    expect(await loadTechnologyCatalog(key)).toBe(catalog);
    expect(getTechnologyCatalog).toHaveBeenCalledTimes(3);
  });
});
