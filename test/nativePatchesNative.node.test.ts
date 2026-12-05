import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";

import { getNativeBinding } from "../src/native/loader";
import { nativePatchesNative, requireNativePatchesCommands } from "../src/utility/nativePatchesNative";

describe("nativePatchesNative adapter", () => {
  it("uses the replaced commands and never falls back", async () => {
    const original = nativePatchesNative.commands;
    nativePatchesNative.commands = () => ({
      nativePatchesDecodeEntry: async () => ({ engine: "rust", ok: false, error: "boom" }),
      nativePatchesInspectPlan: async () => {
        throw new Error("not used");
      },
      nativePatchesProtocolRun: async () => {
        throw new Error("not used");
      },
    });
    try {
      const result = await requireNativePatchesCommands().nativePatchesDecodeEntry({
        packPath: "x",
        entry: { name: "n", file_size: 0, start_pos: 0, is_compressed: false },
      });
      expect(result.error).toBe("boom");
    } finally {
      nativePatchesNative.commands = original;
    }
    nativePatchesNative.commands = () => undefined;
    try {
      expect(() => requireNativePatchesCommands()).toThrow("needs the WHMM native addon");
    } finally {
      nativePatchesNative.commands = original;
    }
  });

  it.skipIf(!getNativeBinding())("decodes a stored entry on the real addon and returns its size and hash", async () => {
    const folder = mkdtempSync(path.join(tmpdir(), "whmm-np-adapter-"));
    try {
      const packPath = path.join(folder, "p.pack");
      writeFileSync(packPath, Buffer.from("hello decoder"));
      const result = await requireNativePatchesCommands().nativePatchesDecodeEntry({
        packPath,
        entry: { name: "n", file_size: 13, start_pos: 0, is_compressed: false },
      });
      expect(result).toEqual({
        engine: "rust",
        ok: true,
        length: 13,
        sha256: "b74564948ed5c3bb209e93f59688607770128e24bcd5564fcf1a2d4abcf7928f",
      });
    } finally {
      rmSync(folder, { recursive: true, force: true });
    }
  });
});
