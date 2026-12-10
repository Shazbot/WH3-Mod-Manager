// The Unit Viewer asset adapters (S18-2) over a mocked backend: they must call the commands, pass the arguments through,
// hand the backend's buffer over without a copy and rethrow a failed command (the protocol answers 500).
import { beforeEach, describe, expect, it, vi } from "vitest";
import { getUnitViewerAssetNative, resolveUnitViewerAssetsNative } from "../../src/backend/unitViewerAssets";

const backend = vi.hoisted(() => ({
  command: vi.fn<(name: string, argsJson: string, requestId: string | null) => Promise<string>>(),
  commandWithBuffers: vi.fn<
    (
      name: string,
      argsJson: string,
      buffers: Uint8Array[],
      requestId: string | null,
    ) => Promise<{
      json: string;
      buffers: Uint8Array[];
    }>
  >(),
}));
vi.mock("../../src/backend/main", () => ({ getMainBackend: () => backend }));

beforeEach(() => {
  backend.command.mockReset();
  backend.commandWithBuffers.mockReset();
});

describe("getUnitViewerAssetNative", () => {
  it("asks the backend, with the path as given, and serves its buffer without a copy", async () => {
    const bytes = new Uint8Array([137, 80, 78, 71, 1, 2]);
    const view = bytes.subarray(2, 5);
    backend.commandWithBuffers.mockResolvedValue({
      json: JSON.stringify({ found: true, mimeType: "image/webp" }),
      buffers: [view],
    });
    const asset = await getUnitViewerAssetNative("s1", "UI\\Golden\\Icon.PNG");
    expect(backend.commandWithBuffers).toHaveBeenCalledTimes(1);
    const [name, argsJson, buffers, requestId] = backend.commandWithBuffers.mock.calls[0];
    expect(name).toBe("unit_viewer_asset");
    expect(JSON.parse(argsJson)).toEqual({ sessionId: "s1", path: "UI\\Golden\\Icon.PNG" });
    expect(buffers).toEqual([]);
    expect(requestId).toBeNull();
    expect(asset?.mimeType).toBe("image/webp");
    expect([...asset!.buffer]).toEqual([78, 71, 1]);
    expect(asset!.buffer.buffer).toBe(bytes.buffer);
    expect(asset!.buffer.byteOffset).toBe(view.byteOffset);
  });

  it("answers undefined (a 404) for found:false and for a missing body, and defaults the MIME type", async () => {
    backend.commandWithBuffers.mockResolvedValueOnce({ json: JSON.stringify({ found: false }), buffers: [] });
    await expect(getUnitViewerAssetNative("s1", "missing.png")).resolves.toBeUndefined();
    backend.commandWithBuffers.mockResolvedValueOnce({ json: JSON.stringify({ found: true }), buffers: [] });
    await expect(getUnitViewerAssetNative("s1", "x.png")).resolves.toBeUndefined();
    backend.commandWithBuffers.mockResolvedValueOnce({
      json: JSON.stringify({ found: true }),
      buffers: [new Uint8Array([1])],
    });
    await expect(getUnitViewerAssetNative("s1", "x")).resolves.toMatchObject({ mimeType: "image/png" });
    expect(backend.commandWithBuffers).toHaveBeenCalledTimes(3);
  });

  it("rethrows a failed command so the protocol answers 500", async () => {
    const failure = new Error(
      JSON.stringify({ code: "INTERNAL", message: "Invalid DDS file: missing or truncated header" }),
    );
    backend.commandWithBuffers.mockRejectedValue(failure);
    await expect(getUnitViewerAssetNative("s1", "mask.dds")).rejects.toBe(failure);
  });
});

describe("resolveUnitViewerAssetsNative", () => {
  it("passes the paths and the warm flag to the backend and returns its answer", async () => {
    backend.command.mockResolvedValue(JSON.stringify({ resolved: ["a.png"], expired: false }));
    await expect(resolveUnitViewerAssetsNative("s1", ["a.png", "b.png"], true)).resolves.toEqual({
      resolved: ["a.png"],
      expired: false,
    });
    expect(backend.command).toHaveBeenCalledTimes(1);
    const [name, argsJson, requestId] = backend.command.mock.calls[0];
    expect(name).toBe("unit_viewer_assets_resolve");
    expect(JSON.parse(argsJson)).toEqual({ sessionId: "s1", paths: ["a.png", "b.png"], warm: true });
    expect(requestId).toBeNull();
    await resolveUnitViewerAssetsNative("s1", [], false);
    expect(JSON.parse(backend.command.mock.calls[1][1])).toEqual({ sessionId: "s1", paths: [], warm: false });
  });

  it("reports an expired session as the backend does", async () => {
    backend.command.mockResolvedValue(JSON.stringify({ resolved: [], expired: true }));
    await expect(resolveUnitViewerAssetsNative("gone", ["a.png"], false)).resolves.toEqual({
      resolved: [],
      expired: true,
    });
  });

  it("lets a backend failure through (details and prewarm answer it as their error)", async () => {
    backend.command.mockRejectedValue(new Error("boom"));
    await expect(resolveUnitViewerAssetsNative("s1", ["a.png"], true)).rejects.toThrow("boom");
  });
});
