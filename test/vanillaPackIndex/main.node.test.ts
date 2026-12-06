import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PackIndexIdentityArgs } from "../../src/backend/bindings";
import type { VanillaPackIndexRequest } from "../../src/vanillaPackIndex/store";

const state = vi.hoisted(() => ({
  nativeEnabled: true,
  userData: "",
  request: undefined as unknown as VanillaPackIndexRequest,
  result: undefined as unknown as { identity: PackIndexIdentityArgs | null; path: string | null; confirmation: number | null },
  ensure: vi.fn(),
  open: vi.fn(),
  tsResolve: vi.fn(),
}));

vi.mock("electron", () => ({ app: { getPath: () => state.userData } }));
vi.mock("../../src/native/loader", () => ({ getNativeBinding: () => state.nativeEnabled ? {} : undefined }));
vi.mock("../../src/backend/main", () => ({
  createMainCommands: () => ({ vanillaPackIndexEnsure: state.ensure, vanillaPackIndexOpen: state.open }),
  subscribeBackendEvents: () => () => undefined,
}));
vi.mock("../../src/vanillaPackIndex/store", () => ({
  captureVanillaPackIndexRequest: () => state.request,
  resolveVanillaPackIndex: state.tsResolve,
  getConfirmedVanillaPackIndexNumber: () => undefined,
}));

import {
  captureMainVanillaPackIndexRequest,
  getConfirmedMainVanillaPackIndexNumber,
  resolveMainVanillaPackIndex,
} from "../../src/vanillaPackIndex/main";

let root = "";

const makeRequest = (): VanillaPackIndexRequest => {
  const dataFolder = path.join(root, "data");
  fs.mkdirSync(dataFolder, { recursive: true });
  fs.writeFileSync(path.join(dataFolder, "manifest.txt"), "vanilla.pack\n");
  fs.writeFileSync(path.join(dataFolder, "vanilla.pack"), "fixture pack");
  const stamp = fs.statSync(path.join(dataFolder, "manifest.txt"));
  const identity = {
    game: "wh3",
    dataFolder,
    manifestSize: stamp.size,
    manifestMtimeMs: stamp.mtimeMs,
    packCount: 1,
  } satisfies PackIndexIdentityArgs;
  return {
    game: "wh3" as VanillaPackIndexRequest["game"],
    dataFolder,
    packNames: ["vanilla.pack"],
    packPaths: () => [path.join(dataFolder, "vanilla.pack")],
    identity: () => identity,
  };
};

describe("main-process vanilla pack index adapter", () => {
  beforeEach(() => {
    state.nativeEnabled = true;
    root = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-wvpi-main-"));
    state.userData = path.join(root, "userData");
    fs.mkdirSync(state.userData);
    state.request = makeRequest();
    state.ensure.mockReset();
    state.open.mockReset();
    state.tsResolve.mockReset();
    const identity = state.request.identity()! as PackIndexIdentityArgs;
    const cachePath = path.join(state.userData, "vanilla-pack-index-wh3.bin");
    fs.writeFileSync(cachePath, "confirmed");
    state.result = { identity, path: cachePath, confirmation: 7 };
    state.ensure.mockResolvedValue(state.result);
    state.open.mockResolvedValue({ status: "ready" });
  });

  afterEach(() => fs.rmSync(root, { recursive: true, force: true }));

  it("routes addon-on requests through native ensure/open and confirms the captured file stamp", async () => {
    const request = captureMainVanillaPackIndexRequest();
    const resolved = await resolveMainVanillaPackIndex(request);
    expect(resolved).toEqual({ arg: { identity: state.result.identity, path: state.result.path }, confirmation: 7 });
    expect(state.ensure).toHaveBeenCalledOnce();
    expect(state.ensure.mock.calls[0][0]).toMatchObject({ game: "wh3", dataFolder: state.request.dataFolder, userDataPath: state.userData });
    expect(state.ensure.mock.calls[0][0].generation).toBeGreaterThan(0);
    expect(state.open).toHaveBeenCalledOnce();
    expect(state.tsResolve).not.toHaveBeenCalled();
    expect(getConfirmedMainVanillaPackIndexNumber(request)).toBe(7);
    fs.writeFileSync(state.result.path!, "replaced with another stamp");
    expect(getConfirmedMainVanillaPackIndexNumber(request)).toBeUndefined();
  });

  it("returns the captured identity without a path after an ensure failure", async () => {
    state.ensure.mockRejectedValueOnce(new Error("ensure failed"));
    const request = captureMainVanillaPackIndexRequest();
    await expect(resolveMainVanillaPackIndex(request)).resolves.toEqual({
      arg: { identity: state.result.identity, path: null },
      confirmation: undefined,
    });
    expect(state.open).not.toHaveBeenCalled();
  });

  it("keeps the TypeScript store path when the addon is off", async () => {
    state.nativeEnabled = false;
    const request = captureMainVanillaPackIndexRequest();
    state.tsResolve.mockResolvedValue({ arg: { identity: state.result.identity, path: null }, confirmation: undefined });
    await expect(resolveMainVanillaPackIndex(request)).resolves.toEqual({
      arg: { identity: state.result.identity, path: null },
      confirmation: undefined,
    });
    expect(state.tsResolve).toHaveBeenCalledOnce();
    expect(state.ensure).not.toHaveBeenCalled();
    expect(state.open).not.toHaveBeenCalled();
  });
});
