import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { IndexRequest, PackIndexIdentityArgs } from "../../src/backend/bindings";
import type { VanillaPackIndexRequest } from "../../src/vanillaPackIndex/store";

// The adapter over Rust's capture, resolve and confirmation (`app/feature` in whmm-backend, tested in cargo): it routes
// to the native calls with the request Rust captured, never decides anything itself, and keeps the TS store for addon-off.
const state = vi.hoisted(() => ({
  nativeEnabled: true,
  captured: undefined as unknown as IndexRequest,
  resolveResult: undefined as unknown as { arg: unknown; confirmation: number | null },
  resolve: vi.fn(),
  captureNative: vi.fn(),
  confirmedNative: vi.fn(),
  tsCapture: vi.fn(),
  tsResolve: vi.fn(),
  tsConfirmed: vi.fn(),
}));

vi.mock("electron", () => ({ app: { getPath: () => "" } }));
vi.mock("../../src/native/loader", () => ({ getNativeBinding: () => (state.nativeEnabled ? {} : undefined) }));
vi.mock("../../src/backend/main", () => ({
  createMainCommands: () => ({ appVanillaIndexResolve: state.resolve }),
  getMainBackend: () => ({
    appCaptureIndexRequest: state.captureNative,
    appConfirmedIndexNumber: state.confirmedNative,
  }),
  subscribeBackendEvents: () => () => undefined,
}));
vi.mock("../../src/vanillaPackIndex/store", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../src/vanillaPackIndex/store")>()),
  captureVanillaPackIndexRequest: state.tsCapture,
  resolveVanillaPackIndex: state.tsResolve,
  getConfirmedVanillaPackIndexNumber: state.tsConfirmed,
}));

import {
  captureMainVanillaPackIndexRequest,
  getConfirmedMainVanillaPackIndexNumber,
  getMainVanillaPackPaths,
  resolveMainVanillaPackIndex,
} from "../../src/vanillaPackIndex/main";

let root = "";
let identity: PackIndexIdentityArgs;

describe("main-process vanilla pack index adapter", () => {
  beforeEach(() => {
    state.nativeEnabled = true;
    root = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-wvpi-main-"));
    const dataFolder = path.join(root, "data");
    fs.mkdirSync(dataFolder, { recursive: true });
    fs.writeFileSync(path.join(dataFolder, "manifest.txt"), "vanilla.pack\n");
    fs.writeFileSync(path.join(dataFolder, "vanilla.pack"), "fixture pack");
    const stamp = fs.statSync(path.join(dataFolder, "manifest.txt"));
    identity = { game: "wh3", dataFolder, manifestSize: stamp.size, manifestMtimeMs: stamp.mtimeMs, packCount: 1 };
    state.captured = {
      game: "wh3",
      dataFolder,
      packNames: ["vanilla.pack", "missing.pack"],
      generation: 4,
      userDataPath: path.join(root, "userData"),
    };
    for (const mock of [state.resolve, state.captureNative, state.confirmedNative, state.tsCapture, state.tsResolve, state.tsConfirmed])
      mock.mockReset();
    state.captureNative.mockImplementation(() => JSON.stringify(state.captured));
    state.resolveResult = { arg: { identity, path: path.join(root, "index.bin") }, confirmation: 7 };
    state.resolve.mockResolvedValue(state.resolveResult);
  });

  afterEach(() => fs.rmSync(root, { recursive: true, force: true }));

  it("takes the capture from Rust and resolves exactly that request through the native command", async () => {
    const request = captureMainVanillaPackIndexRequest();
    // The request has the shape the callers use, built from what Rust captured.
    expect(request).toMatchObject({ game: "wh3", dataFolder: state.captured.dataFolder, packNames: state.captured.packNames });
    expect(request.packPaths()).toEqual([path.join(state.captured.dataFolder!, "vanilla.pack")]);
    expect(getMainVanillaPackPaths(request)).toEqual([path.join(state.captured.dataFolder!, "vanilla.pack")]);
    expect(request.identity()).toMatchObject({ game: "wh3", packCount: 1 });
    expect(state.tsCapture).not.toHaveBeenCalled();

    const resolved = await resolveMainVanillaPackIndex(request, { retryFailedSave: false });
    expect(resolved).toEqual({ arg: state.resolveResult.arg, confirmation: 7 });
    expect(state.resolve).toHaveBeenCalledOnce();
    // The generation and user data folder travel with the request: the TS side never makes them up.
    expect(state.resolve.mock.calls[0][0]).toEqual({ request: state.captured, retryFailedSave: false });
    expect(state.tsResolve).not.toHaveBeenCalled();
  });

  it("asks Rust for the confirmation with the captured request, or with none to capture the current one", () => {
    const request = captureMainVanillaPackIndexRequest();
    state.confirmedNative.mockReturnValueOnce(7).mockReturnValueOnce(null).mockReturnValueOnce(9);
    expect(getConfirmedMainVanillaPackIndexNumber(request)).toBe(7);
    expect(JSON.parse(state.confirmedNative.mock.calls[0][0] as string)).toEqual(state.captured);
    expect(getConfirmedMainVanillaPackIndexNumber(request)).toBeUndefined();
    expect(getConfirmedMainVanillaPackIndexNumber()).toBe(9);
    expect(state.confirmedNative.mock.calls[2][0]).toBeNull();
    // A request this adapter did not capture has nothing confirmed for it, and Rust is not asked.
    state.confirmedNative.mockClear();
    const foreign = { ...request } as VanillaPackIndexRequest;
    expect(getConfirmedMainVanillaPackIndexNumber(foreign)).toBeUndefined();
    expect(state.confirmedNative).not.toHaveBeenCalled();
  });

  it("returns the captured identity without a path after a failed native call, and nothing without a data folder", async () => {
    const request = captureMainVanillaPackIndexRequest();
    state.resolve.mockRejectedValueOnce(new Error("resolve failed"));
    await expect(resolveMainVanillaPackIndex(request)).resolves.toEqual({
      arg: { identity: expect.objectContaining({ game: "wh3", packCount: 1 }), path: null },
      confirmation: undefined,
    });
    state.captured = { ...state.captured, dataFolder: null };
    const without = captureMainVanillaPackIndexRequest();
    await expect(resolveMainVanillaPackIndex(without)).resolves.toEqual({ arg: null, confirmation: undefined });
    expect(state.resolve).toHaveBeenCalledOnce();
  });

  it("keeps the TypeScript store path when the addon is off", async () => {
    state.nativeEnabled = false;
    const own = { game: "wh3", dataFolder: state.captured.dataFolder, packNames: [], packPaths: () => [], identity: () => identity };
    state.tsCapture.mockReturnValue(own);
    state.tsConfirmed.mockReturnValue(3);
    const request = captureMainVanillaPackIndexRequest();
    expect(request).toBe(own);
    state.tsResolve.mockResolvedValue({ arg: { identity, path: null }, confirmation: undefined });
    await expect(resolveMainVanillaPackIndex(request)).resolves.toEqual({ arg: { identity, path: null }, confirmation: undefined });
    expect(getConfirmedMainVanillaPackIndexNumber(request)).toBe(3);
    expect(state.tsResolve).toHaveBeenCalledOnce();
    expect(state.captureNative).not.toHaveBeenCalled();
    expect(state.resolve).not.toHaveBeenCalled();
    expect(state.confirmedNative).not.toHaveBeenCalled();
  });
});
