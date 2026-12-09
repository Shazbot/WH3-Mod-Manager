// The `whmm://visuals-dds/...` branch of the asset protocol (S17-2a): URL parsing, the hover headers (no `immutable`,
// D-HOVER-HEADERS), the 404 without a body and the 500 for an exception.
import { beforeEach, describe, expect, it, vi } from "vitest";

const state = vi.hoisted(() => ({
  handler: undefined as undefined | ((request: { url: string }) => Promise<Response>),
}));
vi.mock("electron", () => ({
  protocol: {
    handle: (_scheme: string, fn: (request: { url: string }) => Promise<Response>) => {
      state.handler = fn;
    },
    registerSchemesAsPrivileged: () => undefined,
  },
}));

import { registerAssetProtocol } from "../src/assetProtocol";
import { visualsDdsPreviewUrl } from "../src/assetUrls";

const resolveVisualsDdsPreview = vi.fn();
const fetchUrl = (url: string) => state.handler!({ url });

beforeEach(() => {
  resolveVisualsDdsPreview.mockReset();
  registerAssetProtocol({
    resolveUnitViewerAsset: async () => undefined,
    resolveVisualsDdsPreview,
    resolveMapCacheImage: async () => undefined,
  });
});

describe("whmm://visuals-dds", () => {
  it("answers 200 with the PNG, image/png and a one year cache that is not immutable", async () => {
    resolveVisualsDdsPreview.mockResolvedValue({ buffer: Buffer.from([137, 80, 78, 71]), mimeType: "image/png" });
    const response = await fetchUrl(visualsDdsPreviewUrl("visuals_a b", "Textures\\A.dds", "C:\\mods\\m.pack"));
    expect(response.status).toBe(200);
    expect(response.headers.get("content-type")).toBe("image/png");
    expect(response.headers.get("cache-control")).toBe("public, max-age=31536000");
    expect(response.headers.get("cache-control")).not.toContain("immutable");
    expect([...new Uint8Array(await response.arrayBuffer())]).toEqual([137, 80, 78, 71]);
    expect(resolveVisualsDdsPreview).toHaveBeenCalledWith("visuals_a b", "textures\\a.dds", "C:\\mods\\m.pack");
  });

  it("passes no pack when the URL has none", async () => {
    resolveVisualsDdsPreview.mockResolvedValue(undefined);
    await fetchUrl(visualsDdsPreviewUrl("s1", "a.dds"));
    expect(resolveVisualsDdsPreview).toHaveBeenCalledWith("s1", "a.dds", undefined);
  });

  it("answers 404 without a body when nothing is found or the URL lacks a segment", async () => {
    resolveVisualsDdsPreview.mockResolvedValue(undefined);
    const missing = await fetchUrl(visualsDdsPreviewUrl("s1", "a.dds"));
    expect(missing.status).toBe(404);
    expect((await missing.arrayBuffer()).byteLength).toBe(0);
    expect((await fetchUrl("whmm://visuals-dds/s1")).status).toBe(404);
    expect((await fetchUrl("whmm://visuals-dds/")).status).toBe(404);
  });

  it("answers 500 and logs when the resolver throws outside the backend call", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    resolveVisualsDdsPreview.mockRejectedValue(new Error("boom"));
    const response = await fetchUrl(visualsDdsPreviewUrl("s1", "a.dds"));
    expect(response.status).toBe(500);
    expect(error.mock.calls[0][0]).toBe("Failed to serve asset:");
    error.mockRestore();
  });
});
