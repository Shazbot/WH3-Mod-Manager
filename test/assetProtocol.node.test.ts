// The Electron half of the asset protocol (T3b): `protocol.handle` forwards every host but `model-preview` to the Rust
// resolver (`app_asset_serve`) and turns its answer into a Response; the icon registry adapters call the Rust commands.
// The resolver itself (statuses, mime types, cache-control, validation) is tested in Rust (`app/feature/asset_tests.rs`).
import { beforeEach, describe, expect, it, vi } from "vitest";

const state = vi.hoisted(() => ({
  handler: undefined as undefined | ((request: { url: string }) => Promise<Response>),
  fetch: undefined as undefined | ((url: string) => Promise<Response>),
}));
vi.mock("electron", () => ({
  protocol: {
    handle: (_scheme: string, fn: (request: { url: string }) => Promise<Response>) => {
      state.handler = fn;
    },
    registerSchemesAsPrivileged: () => undefined,
  },
  net: { fetch: (url: string) => state.fetch!(url) },
}));

const availability = vi.hoisted(() => ({ unavailable: false }));
const backend = vi.hoisted(() => ({
  commandWithBuffers:
    vi.fn<
      (
        name: string,
        argsJson: string,
        buffers: Uint8Array[],
        requestId: string | null,
      ) => Promise<{ json: string; buffers: Uint8Array[] }>
    >(),
}));
vi.mock("../src/backend/main", () => ({
  getMainBackend: () => {
    if (availability.unavailable) throw new Error("The Rust backend needs the WHMM native addon");
    return backend;
  },
  createMainCommands: () => backend,
}));

import { registerAssetProtocol, registerIconAssets, registerModelPreviewFile } from "../src/assetProtocol";

const fetchUrl = (url: string) => state.handler!({ url });
const reply = (answer: object, ...buffers: Uint8Array[]) => ({ json: JSON.stringify(answer), buffers });
const IMMUTABLE = "public, max-age=31536000, immutable";

beforeEach(() => {
  backend.commandWithBuffers.mockReset();
  state.fetch = undefined;
  availability.unavailable = false;
  registerAssetProtocol();
});

describe("the whmm protocol handler", () => {
  it("asks Rust for the whole URL (query included), with no attachment and no request id", async () => {
    backend.commandWithBuffers.mockResolvedValue(reply({ status: 404 }));
    const url = "whmm://visuals-dds/s%201/a.dds?pack=C%3A%5Cm.pack";
    await fetchUrl(url);
    expect(backend.commandWithBuffers).toHaveBeenCalledTimes(1);
    const [name, argsJson, buffers, requestId] = backend.commandWithBuffers.mock.calls[0];
    expect([name, JSON.parse(argsJson), buffers, requestId]).toEqual(["app_asset_serve", { url }, [], null]);
  });

  it("answers 200 with the attachment as the body and Rust's mime type and cache-control, without copying it", async () => {
    const bytes = new Uint8Array([9, 137, 80, 78, 71, 9]);
    const view = bytes.subarray(1, 5);
    backend.commandWithBuffers.mockResolvedValue(
      reply({ status: 200, mime: "image/png", cacheControl: IMMUTABLE }, view),
    );
    const response = await fetchUrl("whmm://icon/3/ui%5Ca.png");
    expect(response.status).toBe(200);
    expect(response.headers.get("content-type")).toBe("image/png");
    expect(response.headers.get("cache-control")).toBe(IMMUTABLE);
    expect([...new Uint8Array(await response.arrayBuffer())]).toEqual([137, 80, 78, 71]);
  });

  it("answers 200 with a file Rust named by streaming it from disk, under Rust's headers", async () => {
    const urls: string[] = [];
    state.fetch = async (url) => {
      urls.push(url);
      return new Response(new Uint8Array([1, 2, 3]), {
        status: 200,
        headers: { "content-type": "application/x-other" },
      });
    };
    backend.commandWithBuffers.mockResolvedValue(
      reply({ status: 200, mime: "image/png", cacheControl: IMMUTABLE, filePath: "C:\\ud\\esf-map-images\\a b.png" }),
    );
    const response = await fetchUrl(`whmm://map-cache/${"a".repeat(64)}/background.png`);
    expect(urls).toEqual(["file:///C:/ud/esf-map-images/a%20b.png"]);
    expect(response.status).toBe(200);
    expect(response.headers.get("content-type")).toBe("image/png");
    expect(response.headers.get("cache-control")).toBe(IMMUTABLE);
    expect([...new Uint8Array(await response.arrayBuffer())]).toEqual([1, 2, 3]);
  });

  it("answers 404 when the named file is gone by the time it is read", async () => {
    backend.commandWithBuffers.mockResolvedValue(reply({ status: 200, mime: "image/png", filePath: "C:\\gone.png" }));
    state.fetch = async () => new Response(undefined, { status: 404 });
    expect((await fetchUrl("whmm://map-cache/x/background.png")).status).toBe(404);
    state.fetch = async () => {
      throw new Error("net::ERR_FILE_NOT_FOUND");
    };
    expect((await fetchUrl("whmm://map-cache/x/background.png")).status).toBe(404);
  });

  it("answers 404 without a body, and 500 without a body for a failure Rust logged", async () => {
    backend.commandWithBuffers.mockResolvedValueOnce(reply({ status: 404 }));
    const missing = await fetchUrl("whmm://icon/1/none.png");
    expect(missing.status).toBe(404);
    expect((await missing.arrayBuffer()).byteLength).toBe(0);
    backend.commandWithBuffers.mockResolvedValueOnce(reply({ status: 500 }));
    const failed = await fetchUrl("whmm://unit-asset/s/mask.dds");
    expect(failed.status).toBe(500);
    expect((await failed.arrayBuffer()).byteLength).toBe(0);
  });

  it("answers 500 and logs when the command itself fails", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    backend.commandWithBuffers.mockRejectedValue(new Error("boom"));
    expect((await fetchUrl("whmm://icon/1/a.png")).status).toBe(500);
    expect(error.mock.calls[0][0]).toBe("Failed to serve asset:");
    error.mockRestore();
  });

  it("answers 404 for everything when the addon is unavailable (WHMM_NATIVE=off), as every host did", async () => {
    availability.unavailable = true;
    expect((await fetchUrl("whmm://icon/1/a.png")).status).toBe(404);
    expect((await fetchUrl("whmm://unit-asset/s/a.png")).status).toBe(404);
    expect(backend.commandWithBuffers).not.toHaveBeenCalled();
  });

  it("sends the model-preview host to Rust like every other", async () => {
    backend.commandWithBuffers.mockResolvedValue(
      reply({ status: 200, mime: "model/gltf-binary", cacheControl: IMMUTABLE }, new Uint8Array([1, 2])),
    );
    const url = "whmm://model-preview/p%201/sub/model.glb";
    const response = await fetchUrl(url);
    expect(response.status).toBe(200);
    expect(response.headers.get("content-type")).toBe("model/gltf-binary");
    expect(response.headers.get("cache-control")).toBe(IMMUTABLE);
    expect([...new Uint8Array(await response.arrayBuffer())]).toEqual([1, 2]);
    expect(JSON.parse(backend.commandWithBuffers.mock.calls[0][1])).toEqual({ url });
  });

  // Last: the Node asset host, once it registered a preview, serves this host itself for the rest of the process.
  it("serves the Node asset host's previews itself and never asks Rust for them", async () => {
    registerModelPreviewFile("node-preview", "/no/such/dir/model.glb");
    expect((await fetchUrl("whmm://model-preview/node-preview/model.glb")).status).toBe(404);
    expect((await fetchUrl("whmm://model-preview/")).status).toBe(404);
    expect(backend.commandWithBuffers).not.toHaveBeenCalled();
  });
});

describe("the icon registry adapters", () => {
  it("registers every icon as an attachment with its path and mime type and returns the generation", async () => {
    backend.commandWithBuffers.mockResolvedValue(reply({ generation: 7 }));
    const first = Buffer.from([1, 2]);
    const second = Buffer.from([3]);
    const generation = await registerIconAssets({
      "ui\\a.png": { buffer: first, mimeType: "image/png" },
      "UI/b.jpg": { buffer: second, mimeType: "image/jpeg" },
    });
    expect(generation).toBe(7);
    const [name, argsJson, buffers, requestId] = backend.commandWithBuffers.mock.calls[0];
    expect(name).toBe("app_icons_register");
    expect(JSON.parse(argsJson)).toEqual({
      icons: [
        { path: "ui\\a.png", mimeType: "image/png" },
        { path: "UI/b.jpg", mimeType: "image/jpeg" },
      ],
    });
    expect(buffers).toEqual([first, second]);
    expect(requestId).toBeNull();
  });

  it("registers an empty set (the generation still moves); the clear is Rust's, on every game switch", async () => {
    backend.commandWithBuffers.mockResolvedValue(reply({ generation: 1 }));
    await expect(registerIconAssets({})).resolves.toBe(1);
    expect(JSON.parse(backend.commandWithBuffers.mock.calls[0][1])).toEqual({ icons: [] });
  });
});
