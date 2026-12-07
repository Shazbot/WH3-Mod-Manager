import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { describe, expect, it } from "vitest";
import { getNativeBinding } from "../src/native/loader";
import { freeBytesNative, getNativeFreeBytes } from "../src/utility/workshopStagingNative";

const MIB = 1024 * 1024;

describe("native free space (S11-3)", () => {
  it("is undefined without the addon and agrees with fs.statfs with it", async () => {
    const folder = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-free-bytes-"));
    try {
      const native = await getNativeFreeBytes(folder);
      if (!getNativeBinding()) {
        expect(native).toBeUndefined();
        return;
      }
      const stats = await fs.promises.statfs(folder);
      const node = Number(stats.bavail) * Number(stats.bsize || 1);
      expect(native).toBeGreaterThan(0);
      // other processes write between the two reads
      expect(Math.abs((native as number) - node)).toBeLessThan(64 * MIB);
      console.log(
        `free-bytes difference: ${Math.abs((native as number) - node)} bytes (native ${native}, node ${node})`,
      );
    } finally {
      fs.rmSync(folder, { recursive: true, force: true });
    }
  });

  it("rejects a missing folder with ENOENT like statfs", async (context) => {
    if (!freeBytesNative.commands()) return context.skip("no addon");
    const missing = path.join(os.tmpdir(), "whmm-free-bytes-missing-" + process.pid);
    await expect(getNativeFreeBytes(missing)).rejects.toMatchObject({ code: "ENOENT" });
  });
});
