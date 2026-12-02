import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

import { readPackHeader } from "../src/packFileHandler";
import { writeCopyPack } from "../src/packFileSerializer";
import BinaryFile from "../src/utility/binaryFile";

const TIMEOUT_MS = 1000;

// The unpatched binary-file leaves these promises pending forever, so race them against a timer.
const settleWithin = async <T>(promise: Promise<T>, label: string): Promise<PromiseSettledResult<T>> => {
  let timer: NodeJS.Timeout | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error(`${label} did not settle within ${TIMEOUT_MS}ms`)), TIMEOUT_MS);
  });
  try {
    return await Promise.race([
      promise.then(
        (value): PromiseSettledResult<T> => ({ status: "fulfilled", value }),
        (reason): PromiseSettledResult<T> => ({ status: "rejected", reason }),
      ),
      timeout,
    ]);
  } finally {
    clearTimeout(timer);
  }
};

describe("BinaryFile failed open", () => {
  let tempDir: string;

  beforeAll(async () => {
    tempDir = await mkdtemp(path.join(tmpdir(), "whmm-binaryfile-"));
  });

  afterAll(async () => {
    await rm(tempDir, { recursive: true, force: true });
  });

  it("rejects open() on a missing file with ENOENT", async () => {
    const file = new BinaryFile(path.join(tempDir, "missing.pack"), "r", true);
    const result = await settleWithin(file.open(), "open");
    expect(result.status).toBe("rejected");
    expect((result as PromiseRejectedResult).reason).toMatchObject({ code: "ENOENT" });
  });

  it("resolves close() after a failed open", async () => {
    const file = new BinaryFile(path.join(tempDir, "missing.pack"), "r", true);
    await settleWithin(file.open(), "open");
    const result = await settleWithin(file.close(), "close");
    expect(result.status).toBe("fulfilled");
  });

  it("opens, reads and closes a real file, and tolerates a double close", async () => {
    const filePath = path.join(tempDir, "real.bin");
    await writeFile(filePath, Buffer.from([1, 2, 3, 4]));
    const file = new BinaryFile(filePath, "r", true);
    expect((await settleWithin(file.open(), "open")).status).toBe("fulfilled");
    expect(await file.readInt32()).toBe(0x04030201);
    expect((await settleWithin(file.close(), "close")).status).toBe("fulfilled");
    expect((await settleWithin(file.close(), "second close")).status).toBe("fulfilled");
  });

  it("lets readPackHeader return for a missing pack", async () => {
    const result = await settleWithin(readPackHeader(path.join(tempDir, "gone.pack")), "readPackHeader");
    expect(result.status).toBe("fulfilled");
    expect((result as PromiseFulfilledResult<{ isMovie: boolean }>).value.isMovie).toBe(false);
  });

  it("lets a pack writer settle when its target directory does not exist", async () => {
    const sourcePath = path.join(tempDir, "source.pack");
    await writeFile(sourcePath, Buffer.alloc(32));
    const sourceMod = {
      path: sourcePath,
      packHeader: { header: "PFH5", byteMask: 3, refFileCount: 0, pack_file_index_size: 0 },
      packedFiles: [{ name: "a.txt", file_size: 0, start_pos: 0, is_compressed: false }],
      dependencyPacks: [],
    };
    const target = path.join(tempDir, "no-such-dir", "out.pack");
    const result = await settleWithin(
      writeCopyPack(sourcePath, target, [], sourceMod as unknown as Parameters<typeof writeCopyPack>[3]),
      "writeCopyPack",
    );
    // The open error reaches the caller instead of hanging or being swallowed.
    expect(result.status).toBe("rejected");
  });
});
