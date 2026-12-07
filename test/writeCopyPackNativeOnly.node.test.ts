import { existsSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { writeRawPack } from "../src/packCore";
import { getNativeBinding } from "../src/native/loader";
import { copyPackNative, readPack, writeCopyPack } from "../src/packFileSerializer";
import type { PackedFile } from "../src/packFileTypes";

vi.mock("../src/native/zstd", () => ({
  decompress: vi.fn(async (input: Uint8Array) => input),
}));
vi.mock("electron-is-dev", () => ({
  default: false,
}));

/**
 * With the addon on, a `writeCopyPack` input only the Node writer can handle is an error and never a silent fallback
 * (S11-2). With `WHMM_NATIVE=off` the Node writer still runs. Both inputs here are synthetic: no app caller builds them.
 */
const NAMES = ["a\\one.txt", "b\\two.txt", "c\\three.txt"];
let directory = "";
let nodeWrites: ReturnType<typeof vi.spyOn>;
beforeEach(() => {
  nodeWrites = vi.spyOn(copyPackNative, "writeNode");
  vi.spyOn(console, "log").mockImplementation(() => undefined);
});
afterEach(async () => {
  vi.restoreAllMocks();
  if (directory) await rm(directory, { recursive: true, force: true });
  directory = "";
});

const buildSource = async () => {
  directory = await mkdtemp(path.join(tmpdir(), "whmm-copy-native-only-"));
  const source = path.join(directory, "source.pack");
  await writeRawPack(
    source,
    NAMES.map((name) => ({ name, buffer: Buffer.from(`data of ${name}`), is_compressed: false })),
    { game: "wh3", byteMask: 3, refFileCount: 0, headerBuffer: Buffer.from([255, 255, 255, 127]), dependencies: [] },
  );
  return { source, output: path.join(directory, "out.pack") };
};
const replacement = (name: string, text: string, fileSize = Buffer.byteLength(text)) =>
  ({
    name,
    file_size: fileSize,
    start_pos: 0,
    schemaFields: [{ type: "Buffer", fields: [{ type: "Buffer", val: Buffer.from(text) }] }],
  }) as unknown as PackedFile;

describe("writeCopyPack inputs the native writer is not given", () => {
  it("an unsorted source throws with the addon on and is written by Node with it off", async () => {
    const { source, output } = await buildSource();
    const read = await readPack(source, { skipParsingTables: true, skipVanillaIndexCache: true });
    // Neither sorted by name nor in index order.
    const unsorted = { ...read, packedFiles: [...read.packedFiles].reverse() };
    const write = writeCopyPack(source, output, [replacement(NAMES[1], "replaced")], unsorted);
    if (getNativeBinding()) {
      await expect(write).rejects.toThrow(
        /^Pack write could not run natively: .*neither sorted by name nor in index order/,
      );
      expect(nodeWrites).not.toHaveBeenCalled();
      expect(existsSync(output)).toBe(false);
    } else {
      await write;
      expect(nodeWrites).toHaveBeenCalledTimes(1);
      const written = await readPack(output, { skipParsingTables: true, skipVanillaIndexCache: true });
      expect(written.packedFiles.map((file) => file.name).sort()).toEqual([...NAMES].sort());
    }
  });

  it("an entry whose bytes disagree with its size throws, naming the entry and both sizes, with the addon on", async () => {
    const { source, output } = await buildSource();
    const read = await readPack(source, { skipParsingTables: true, skipVanillaIndexCache: true });
    const write = writeCopyPack(source, output, [replacement(NAMES[0], "four", 9)], read);
    if (getNativeBinding()) {
      await expect(write).rejects.toThrow(
        `Pack write could not run natively: entry ${NAMES[0]} has 4 bytes, expected 9`,
      );
      expect(nodeWrites).not.toHaveBeenCalled();
    } else {
      await write;
      expect(nodeWrites).toHaveBeenCalledTimes(1);
    }
  });
});
