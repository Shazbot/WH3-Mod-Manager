import { mkdir, readdir, readFile, rm } from "node:fs/promises";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { getNativeBinding } from "../src/native/loader";

import { copyPackNative, fakeUpdateModPack, readPack } from "../src/packFileSerializer";
import { modFileActionsNative, type ModFileActionCommands } from "../src/utility/modFileActionsNative";
import {
  createEnvironment,
  restoreEnvironment,
  writeTestPack,
  type TestEnvironment,
} from "./helpers/partialFlowFixtures";

// The move is injected through the adapter, so the test runs on Rust and on Node (`WHMM_NATIVE=off`).
const moveMock = vi.fn<ModFileActionCommands["replace"]>();
let nodeWrites: ReturnType<typeof vi.spyOn> | undefined;
const injectMove = () => {
  nodeWrites = vi.spyOn(copyPackNative, "writeNode");
  const original = modFileActionsNative.commands.bind(modFileActionsNative);
  vi.spyOn(modFileActionsNative, "commands").mockImplementation(() => ({ ...original(), replace: moveMock }));
};
vi.mock("../src/native/zstd", () => ({
  decompress: vi.fn(async (input: Uint8Array) => input),
}));
vi.mock("electron-is-dev", () => ({
  default: false,
}));

let environment: TestEnvironment | undefined;
afterEach(async () => {
  // With the addon on, no write may reach the Node writer.
  if (getNativeBinding() && nodeWrites) expect(nodeWrites).not.toHaveBeenCalled();
  nodeWrites = undefined;
  moveMock.mockReset();
  vi.restoreAllMocks();
  await environment?.cleanup();
  environment = undefined;
  restoreEnvironment();
});

describe("fakeUpdateModPack when the final move fails", () => {
  const setup = async () => {
    environment = await createEnvironment([]);
    injectMove();
    const folder = path.join(environment.directory, "mods");
    await mkdir(folder, { recursive: true });
    const modPath = path.join(folder, "mod.pack");
    await writeTestPack(modPath, [{ name: "text\\blob.bin", buffer: Buffer.from("some bytes") }]);
    return { backupFolder: path.join(folder, "whmm_backups"), modPath, original: await readFile(modPath) };
  };

  it("keeps the updated copy when the failed move already removed the mod", async () => {
    const { backupFolder, modPath, original } = await setup();
    moveMock.mockImplementation(async (_source: string, destination: string) => {
      await rm(destination, { force: true });
      throw new Error("rename failed");
    });
    await expect(fakeUpdateModPack({ name: "mod.pack", path: modPath })).rejects.toThrow(/mod is gone/);
    expect(moveMock).toHaveBeenCalledTimes(1);
    const names = await readdir(backupFolder);
    const kept = names.filter((name) => name.includes("-NEW-"));
    const backups = names.filter((name) => !name.includes("-NEW-"));
    expect(kept).toHaveLength(1);
    expect(backups).toHaveLength(1);
    const pack = await readPack(path.join(backupFolder, kept[0]), { skipParsingTables: true });
    expect(pack.packedFiles.map((file) => file.name)).toContain("whmm_update.txt");
    expect(await readFile(path.join(backupFolder, backups[0]))).toEqual(original);
  });

  it("removes the updated copy when the failed move leaves the mod in place", async () => {
    const { backupFolder, modPath, original } = await setup();
    moveMock.mockRejectedValue(new Error("rename failed"));
    await expect(fakeUpdateModPack({ name: "mod.pack", path: modPath })).rejects.toThrow(/rename failed/);
    expect(moveMock).toHaveBeenCalledTimes(1);
    expect(await readFile(modPath)).toEqual(original);
    const names = await readdir(backupFolder);
    expect(names.some((name) => name.includes("-NEW-"))).toBe(false);
    expect(names).toHaveLength(1);
  });
});
