// The Unit Viewer asset adapter (S18-2) over a mocked backend: it must call the command and pass the arguments through
// (the `whmm://unit-asset` reads moved into the Rust asset resolver in T3b).
import { beforeEach, describe, expect, it, vi } from "vitest";
import { resolveUnitViewerAssetsNative } from "../../src/backend/unitViewerAssets";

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
