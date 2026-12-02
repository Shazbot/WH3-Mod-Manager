import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import * as nodePath from "node:path";
import { afterEach, expect, it, vi } from "vitest";

const paths = vi.hoisted(() => ({ saveFolder: "" }));

vi.mock("../src/native/zstd", () => ({
  compress: async (value: Uint8Array) => value,
  decompress: async (value: Uint8Array) => value,
}));
vi.mock("../src/gameSaves", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../src/gameSaves")>()),
  getSavesFolderPath: () => paths.saveFolder,
}));

import BinaryFile from "../src/utility/binaryFile";
import { getPacksInSave } from "../src/packFileSerializer";

const temporaryFolders: string[] = [];

afterEach(async () => {
  paths.saveFolder = "";
  await Promise.all(temporaryFolders.splice(0).map((folder) => rm(folder, { recursive: true, force: true })));
});

const makeSave = async (name: string, contents: string) => {
  const saveFolder = await mkdtemp(nodePath.join(tmpdir(), "whmm-get-packs-in-save-"));
  temporaryFolders.push(saveFolder);
  paths.saveFolder = saveFolder;
  await writeFile(nodePath.join(saveFolder, name), Buffer.from(contents, "ascii"));
};

it("closes the save after reading and before returning its pack names", async () => {
  const saveName = "isolated-success.save";
  await makeSave(saveName, "\0first.pack\0second.pack\0");
  const close = vi.spyOn(BinaryFile.prototype, "close");

  expect(await getPacksInSave(saveName)).toEqual(["first.pack", "second.pack"]);
  expect(close).toHaveBeenCalledOnce();
  expect(close.mock.instances[0]).toBeInstanceOf(BinaryFile);
});

it("closes the save when reading rejects and preserves the empty-result behavior", async () => {
  const saveName = "isolated-rejected-read.save";
  await makeSave(saveName, "\0ignored.pack\0");
  vi.spyOn(console, "log").mockImplementation(() => undefined);
  const read = vi.spyOn(BinaryFile.prototype, "read").mockRejectedValueOnce(new Error("read failed"));
  const close = vi.spyOn(BinaryFile.prototype, "close");

  expect(await getPacksInSave(saveName)).toEqual([]);
  expect(read).toHaveBeenCalledOnce();
  expect(close).toHaveBeenCalledOnce();
  expect(close.mock.instances[0]).toBeInstanceOf(BinaryFile);
});
