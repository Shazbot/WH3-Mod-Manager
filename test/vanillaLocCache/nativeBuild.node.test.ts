import { afterEach, beforeEach, describe, expect, it } from "vitest";
import * as crypto from "crypto";
import * as fs from "fs";
import * as nodePath from "path";
import * as os from "os";

import { getNativeBinding, resetNativeBindingForTests } from "../../src/native/loader";
import { indexExactVanillaLocPackSet } from "../../src/vanillaLocCache/exactSource";
import { buildVanillaLocCacheBytesNative, buildVanillaLocCacheExact } from "../../src/vanillaLocCache/nativeBuild";
import { createMemorySource, openVanillaLocCache } from "../../src/vanillaLocCache/read";
import { locTable, writePack } from "../helpers/vanillaCacheSynthetic";
import { ASTRAL, BMP_HIGH, dumpLocCache, writeLocPacks } from "../helpers/vanillaLocCacheFixtures";
import goldens from "../fixtures/vanillaCacheGoldens.json";

const binding = getNativeBinding();
const sha256 = (bytes: Uint8Array) => crypto.createHash("sha256").update(bytes).digest("hex");

let directory: string;
beforeEach(() => {
  directory = fs.mkdtempSync(nodePath.join(os.tmpdir(), "whmm-native-loccache-"));
});
afterEach(() => fs.rmSync(directory, { recursive: true, force: true }));

describe.skipIf(!binding)("native vanilla LOC cache build", () => {
  // Goldens: the output of the former TypeScript builder (`buildVanillaLocCacheBytes`) on these inputs.
  for (const order of ["gui", "packIndex"] as const) {
    it(`is byte-identical to the frozen TypeScript golden (${order} order)`, async () => {
      const packSet = indexExactVanillaLocPackSet(await writeLocPacks(directory), "wh3", order);
      const actual = await buildVanillaLocCacheBytesNative(binding!, packSet);
      // The raw bytes embed the temp pack path (source labels), so the golden pins the decoded entries.
      const dump = dumpLocCache(actual, fs.realpathSync.native(directory));
      expect(JSON.parse(dump).count).toBe(goldens.loc[order].count);
      expect(sha256(Buffer.from(dump))).toBe(goldens.loc[order].dumpSha256);

      const reader = openVanillaLocCache(createMemorySource(actual));
      expect(reader).toBeDefined();
      expect(reader!.get("shared_key")).toBe("override");
      expect(reader!.get("only_second")).toBe("x");
      expect(reader!.get("only_first")).toBe("overridden");
      expect(reader!.get("new_key")).toBe("n");
      expect(reader!.get("unicode_ключ_日本")).toBe("値 ✓ ñ");
      expect(reader!.get(`astral_${ASTRAL}`)).toBe("");
      expect(reader!.get(`bmp_${BMP_HIGH}`)).toBe("bmp");
      expect(reader!.get("many_prefix_0001_4")).toBe("v4");
      expect(reader!.get("")).toBeUndefined();
      reader!.close();
    });
  }

  it("handles an empty pack set and packs without loc entries", async () => {
    const empty = await writePack(directory, "empty.pack", [{ name: "text\\x.txt", buffer: Buffer.from("x") }]);
    const packSet = indexExactVanillaLocPackSet([empty], "wh3", "gui");
    const actual = await buildVanillaLocCacheBytesNative(binding!, packSet);
    expect(sha256(actual)).toBe(goldens.loc.noLocEntries.sha256);
    expect(actual.length).toBe(goldens.loc.noLocEntries.length);
    const none = indexExactVanillaLocPackSet([], "wh3", "gui");
    const noneActual = await buildVanillaLocCacheBytesNative(binding!, none);
    expect(sha256(noneActual)).toBe(goldens.loc.noPacks.sha256);
  });

  it("rejects a lone surrogate instead of falling back, and builds through the runtime wrapper", async () => {
    const packs = await writeLocPacks(directory, [
      { name: "text\\db\\surrogate.loc", buffer: locTable([["lone", [0xd800]]]) },
    ]);
    const packSet = indexExactVanillaLocPackSet(packs, "wh3", "gui");
    await expect(buildVanillaLocCacheExact(packSet, { isCancelled: () => false })).rejects.toThrow();

    const good = indexExactVanillaLocPackSet(await writeLocPacks(nodePath.join(directory, "second")), "wh3", "gui");
    const bytes = await buildVanillaLocCacheExact(good, { isCancelled: () => false });
    const dump = dumpLocCache(bytes!, fs.realpathSync.native(nodePath.join(directory, "second")));
    expect(sha256(Buffer.from(dump))).toBe(goldens.loc.gui.dumpSha256);
  });

  it("rejects when cancelled", async () => {
    const packSet = indexExactVanillaLocPackSet(await writeLocPacks(directory), "wh3", "gui");
    const token = new binding!.CancelToken();
    token.cancel();
    await expect(buildVanillaLocCacheBytesNative(binding!, packSet, token)).rejects.toThrow(/canceled/);
    expect(await buildVanillaLocCacheExact(packSet, { isCancelled: () => true })).toBeUndefined();
  });
});

describe("native vanilla LOC cache build without the addon", () => {
  const env = process.env;
  afterEach(() => {
    delete env.WHMM_NATIVE;
    resetNativeBindingForTests();
  });

  it("throws the clear requireNativeBinding error under WHMM_NATIVE=off", async () => {
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    const none = indexExactVanillaLocPackSet([], "wh3", "gui");
    await expect(buildVanillaLocCacheExact(none, { isCancelled: () => false })).rejects.toThrow(
      /The vanilla localisation cache build needs the WHMM native addon/,
    );
  });
});
