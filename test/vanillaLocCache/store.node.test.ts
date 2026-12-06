import { afterEach, describe, expect, it, vi } from "vitest";
import * as fs from "fs";
import * as nodePath from "path";
import * as os from "os";
import * as crypto from "crypto";
import { getNativeBinding } from "../../src/native/loader";
import { dumpRustLoc, dumpTsLoc, commands } from "../helpers/vanillaCacheParity";
import { buildVanillaLocCacheBytes, type VanillaLocCacheEntry } from "../helpers/tsVanillaCacheBuilders";
import { getVanillaLocCacheFilePath } from "../../src/vanillaLocCache/identity";
import { assertOrRegenerateGolden, verifyFixtureManifest } from "../helpers/cacheParity/manifest";
import storeInput from "../fixtures/cacheParity/wlcc/store/input.json";

import {
  closeVanillaLocCaches,
  getVanillaLocCacheIdentity,
  openOrBuildVanillaLocCache,
  VanillaLocCacheBuildCanceled,
} from "../../src/vanillaLocCache/store";

// The Rust builder needs real packs; these tests are about the store (identity, stamps, sharing,
// cancellation), so the builder is replaced by a double that builds from injected entries.
vi.mock("../../src/vanillaLocCache/nativeBuild", () => ({
  buildVanillaLocCacheExact: async (
    packSet: { readEntries: () => unknown },
    runtime: { isCancelled: () => boolean },
  ) => {
    const entries = (await packSet.readEntries()) as Iterable<VanillaLocCacheEntry>;
    if (runtime.isCancelled()) return undefined;
    return buildVanillaLocCacheBytes(entries);
  },
}));

const fakePackSet = (readEntries: () => unknown) => ({ readEntries }) as never;

const makeWorkspace = () => {
  const root = fs.mkdtempSync(nodePath.join(os.tmpdir(), "whmm-loc-cache-"));
  const packPath = nodePath.join(root, "local_en.pack");
  fs.writeFileSync(packPath, "vanilla locs");
  return { userDataPath: root, packPath };
};

afterEach(() => closeVanillaLocCaches());

describe("vanilla loc cache store", () => {
  it("writes a TS-built WLCC and identity sidecar to isolated userData with an ordered override", async () => {
    verifyFixtureManifest(nodePath.join(process.cwd(), "test/fixtures/cacheParity/manifest.json"));
    const { userDataPath, packPath: basePackPath } = makeWorkspace();
    const laterPackPath = nodePath.join(userDataPath, "later.pack");
    fs.writeFileSync(laterPackPath, "later localisation pack");
    const mtime = new Date(1_700_000_000_000);
    fs.utimesSync(basePackPath, mtime, mtime);
    fs.utimesSync(laterPackPath, mtime, mtime);
    const packPaths = [basePackPath, laterPackPath];
    const entries = storeInput.entries as unknown as VanillaLocCacheEntry[];
    const request = {
      userDataPath,
      game: storeInput.game,
      packPaths,
      packSet: fakePackSet(() => entries),
      sourceFormat: storeInput.sourceFormat,
      decoderRevision: storeInput.decoderRevision,
      orderFingerprint: storeInput.orderFingerprint,
    };

    const reader = await openOrBuildVanillaLocCache(request);
    expect(reader).toBeDefined();
    expect(reader!.get("shared_key")).toBe("override");
    const cachePath = getVanillaLocCacheFilePath(userDataPath, storeInput.game, packPaths);
    const stampPath = `${cachePath}.id`;
    const stamp = JSON.parse(fs.readFileSync(stampPath, "utf8")) as Record<string, unknown>;
    const ts = dumpTsLoc(cachePath);
    expect(ts.status).toBe("ready");
    const entriesGolden = ts.entries?.map((entry) => [
      entry.key,
      entry.value,
      entry.rank,
      entry.sourceLabel,
      entry.rowIndex,
    ]);
    assertOrRegenerateGolden(nodePath.join(process.cwd(), "test/fixtures/cacheParity/wlcc/store/golden.json"), {
      entryCount: ts.count,
      stampFields: Object.keys(stamp).sort(),
      contentSha256: stamp.contentSha256,
      entries: entriesGolden,
    });
    expect(stamp.identity).toBeTruthy();
    expect(stamp.identity).toBe(getVanillaLocCacheIdentity(storeInput.game, packPaths));
    expect(stamp.sourceFormat).toBe(storeInput.sourceFormat);
    expect(stamp.decoderRevision).toBe(storeInput.decoderRevision);
    expect(stamp.orderFingerprint).toBe(storeInput.orderFingerprint);

    if (process.env.WHMM_NATIVE === "off") {
      console.info("Skipping Rust WLCC reader because WHMM_NATIVE=off; TS store output and sidecar were checked.");
      return;
    }
    expect(getNativeBinding()).toBeTruthy();
    const status = await commands().nativeStatus({});
    expect(status.commands).toContain("vanilla_loc_cache_open");
    expect(await dumpRustLoc(cachePath, { getKeys: Object.keys(ts.gets ?? {}) })).toEqual(ts);
  });

  it("builds once, then serves later sessions from the file without re-reading the packs", async () => {
    const { userDataPath, packPath } = makeWorkspace();
    const readEntries = vi.fn(() => [["land_units_onscreen_name_alpha", "Alpha"] as const]);
    const request = { userDataPath, game: "wh3", packPaths: [packPath], packSet: fakePackSet(readEntries) };

    const first = await openOrBuildVanillaLocCache(request);
    expect(first?.get("land_units_onscreen_name_alpha")).toBe("Alpha");
    expect(readEntries).toHaveBeenCalledTimes(1);

    // A fresh session: the in-memory reader is gone, but the file on disk still applies.
    closeVanillaLocCaches();
    const second = await openOrBuildVanillaLocCache(request);
    expect(second?.get("land_units_onscreen_name_alpha")).toBe("Alpha");
    expect(readEntries).toHaveBeenCalledTimes(1);
  });

  it("rebuilds once a localisation pack changes", async () => {
    const { userDataPath, packPath } = makeWorkspace();
    const readEntries = vi.fn(() => [["key", "before"] as const]);
    const request = { userDataPath, game: "wh3", packPaths: [packPath], packSet: fakePackSet(readEntries) };

    expect((await openOrBuildVanillaLocCache(request))?.get("key")).toBe("before");

    closeVanillaLocCaches();
    // A game patch: same path, different bytes and mtime.
    fs.writeFileSync(packPath, "patched vanilla locs, longer than before");
    readEntries.mockReturnValue([["key", "after"] as const]);

    expect((await openOrBuildVanillaLocCache(request))?.get("key")).toBe("after");
    expect(readEntries).toHaveBeenCalledTimes(2);
  });

  it("shares one build between callers that arrive together", async () => {
    const { userDataPath, packPath } = makeWorkspace();
    const readEntries = vi.fn(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10));
      return [["key", "value"] as const];
    });
    const request = { userDataPath, game: "wh3", packPaths: [packPath], packSet: fakePackSet(readEntries) };

    const [first, second, third] = await Promise.all([
      openOrBuildVanillaLocCache(request),
      openOrBuildVanillaLocCache(request),
      openOrBuildVanillaLocCache(request),
    ]);

    expect(readEntries).toHaveBeenCalledTimes(1);
    expect(first?.get("key")).toBe("value");
    expect(second).toBe(first);
    expect(third).toBe(first);
  });

  it("gives up rather than retrying a build that throws", async () => {
    const { userDataPath, packPath } = makeWorkspace();
    const readEntries = vi.fn(() => {
      throw new Error("the loc packs could not be read");
    });
    const request = { userDataPath, game: "wh3", packPaths: [packPath], packSet: fakePackSet(readEntries) };

    expect(await openOrBuildVanillaLocCache(request)).toBeUndefined();
    expect(await openOrBuildVanillaLocCache(request)).toBeUndefined();
    // The caller falls back to the live path; repeating a failing multi-second build helps nobody.
    expect(readEntries).toHaveBeenCalledTimes(1);
  });

  it("does not persist or abandon a canceled build", async () => {
    const { userDataPath, packPath } = makeWorkspace();
    const readEntries = vi
      .fn()
      .mockImplementationOnce(() => {
        throw new VanillaLocCacheBuildCanceled();
      })
      .mockReturnValue([["key", "rebuilt"] as const]);
    const request = { userDataPath, game: "wh3", packPaths: [packPath], packSet: fakePackSet(readEntries) };

    expect(await openOrBuildVanillaLocCache(request)).toBeUndefined();
    expect(fs.readdirSync(userDataPath).some((entry) => entry.endsWith(".bin"))).toBe(false);
    expect((await openOrBuildVanillaLocCache(request))?.get("key")).toBe("rebuilt");
    expect(readEntries).toHaveBeenCalledTimes(2);
  });

  it("does not publish or abandon a build canceled after staging", async () => {
    const { userDataPath, packPath } = makeWorkspace();
    const readEntries = vi.fn(() => [["key", "retryable"] as const]);
    let cancellationChecks = 0;
    const request = {
      userDataPath,
      game: "wh3",
      packPaths: [packPath],
      packSet: fakePackSet(readEntries),
      shouldCancel: () => ++cancellationChecks >= 3,
    };

    expect(await openOrBuildVanillaLocCache(request)).toBeUndefined();
    expect(fs.readdirSync(userDataPath).some((entry) => entry.endsWith(".bin"))).toBe(false);
    expect(fs.readdirSync(userDataPath).some((entry) => entry.endsWith(".bin.id"))).toBe(false);
    expect(fs.readdirSync(userDataPath).some((entry) => entry.endsWith(".building"))).toBe(false);

    request.shouldCancel = () => false;
    expect((await openOrBuildVanillaLocCache(request))?.get("key")).toBe("retryable");
    expect(readEntries).toHaveBeenCalledTimes(2);
  });

  it("keys identity on the packs, not on unrelated changes", async () => {
    const { packPath } = makeWorkspace();
    const other = `${packPath}.other`;
    fs.writeFileSync(other, "another language");

    const base = getVanillaLocCacheIdentity("wh3", [packPath]);
    expect(getVanillaLocCacheIdentity("wh3", [packPath])).toBe(base);
    expect(getVanillaLocCacheIdentity("wh3", [packPath, other])).not.toBe(base);
    expect(getVanillaLocCacheIdentity("wh2", [packPath])).not.toBe(base);
    // Order counts: packs are folded last-wins, so swapping two of them is a different cache. A
    // language pack listed after English means something different from one listed before it.
    expect(getVanillaLocCacheIdentity("wh3", [other, packPath])).not.toBe(
      getVanillaLocCacheIdentity("wh3", [packPath, other]),
    );
  });

  it("gives consumers with different pack sets their own file instead of evicting each other", async () => {
    const { userDataPath, packPath } = makeWorkspace();
    const otherPack = `${packPath}.data`;
    fs.writeFileSync(otherPack, "another vanilla pack");

    // Two consumers of the same game that disagree about which packs they read locs from.
    const narrow = vi.fn(() => [["key", "narrow"] as const]);
    const broad = vi.fn(() => [["key", "broad"] as const]);
    const narrowRequest = { userDataPath, game: "wh3", packPaths: [packPath], packSet: fakePackSet(narrow) };
    const broadRequest = {
      userDataPath,
      game: "wh3",
      packPaths: [packPath, otherPack],
      packSet: fakePackSet(broad),
    };

    expect((await openOrBuildVanillaLocCache(narrowRequest))?.get("key")).toBe("narrow");
    expect((await openOrBuildVanillaLocCache(broadRequest))?.get("key")).toBe("broad");

    // Both files survive, so neither consumer rebuilds just because the other ran.
    closeVanillaLocCaches();
    expect((await openOrBuildVanillaLocCache(narrowRequest))?.get("key")).toBe("narrow");
    expect((await openOrBuildVanillaLocCache(broadRequest))?.get("key")).toBe("broad");
    expect(narrow).toHaveBeenCalledTimes(1);
    expect(broad).toHaveBeenCalledTimes(1);
  });

  it("reuses one file per pack set across game patches rather than accumulating them", async () => {
    const { userDataPath, packPath } = makeWorkspace();
    const request = {
      userDataPath,
      game: "wh3",
      packPaths: [packPath],
      packSet: fakePackSet(() => [["key", "value"] as const]),
    };
    await openOrBuildVanillaLocCache(request);
    closeVanillaLocCaches();
    fs.writeFileSync(packPath, "patched vanilla locs, a different length entirely");
    await openOrBuildVanillaLocCache(request);

    expect(fs.readdirSync(userDataPath).filter((entry) => entry.endsWith(".bin"))).toHaveLength(1);
  });

  it("rebuilds rather than serving a cache built with the packs in the other order", async () => {
    const { userDataPath, packPath } = makeWorkspace();
    const preferred = `${packPath}.de`;
    fs.writeFileSync(preferred, "the player's language");

    // English first, preferred language last: the later pack wins.
    const build = vi.fn(() => [["key", "value"] as const]);
    await openOrBuildVanillaLocCache({
      userDataPath,
      game: "wh3",
      packPaths: [packPath, preferred],
      packSet: fakePackSet(build),
    });
    closeVanillaLocCaches();

    // The same packs the other way round must not be served the file built for the first order.
    const rebuilt = vi.fn(() => [["key", "other order"] as const]);
    const reader = await openOrBuildVanillaLocCache({
      userDataPath,
      game: "wh3",
      packPaths: [preferred, packPath],
      packSet: fakePackSet(rebuilt),
    });

    expect(rebuilt).toHaveBeenCalledTimes(1);
    expect(reader?.get("key")).toBe("other order");
  });

  it("does not accept a cache file left over from a different pack set", async () => {
    const { userDataPath, packPath } = makeWorkspace();
    await openOrBuildVanillaLocCache({
      userDataPath,
      game: "wh3",
      packPaths: [packPath],
      packSet: fakePackSet(() => [["key", "value"] as const]),
    });
    closeVanillaLocCaches();

    // The stamp no longer matches, so the file must be rebuilt rather than trusted.
    const stamp = fs.readdirSync(userDataPath).find((entry) => entry.endsWith(".bin.id"))!;
    expect(stamp).toBeDefined();
    fs.writeFileSync(nodePath.join(userDataPath, stamp), "stale identity");
    const rebuilt = vi.fn(() => [["key", "rebuilt"] as const]);
    const reader = await openOrBuildVanillaLocCache({
      userDataPath,
      game: "wh3",
      packPaths: [packPath],
      packSet: fakePackSet(rebuilt),
    });

    expect(rebuilt).toHaveBeenCalledTimes(1);
    expect(reader?.get("key")).toBe("rebuilt");
  });

  it("verifies the published content checksum and rebuilds a corrupted file", async () => {
    const { userDataPath, packPath } = makeWorkspace();
    const readEntries = vi.fn(() => [["key", "original"] as const]);
    const request = { userDataPath, game: "wh3", packPaths: [packPath], packSet: fakePackSet(readEntries) };
    expect((await openOrBuildVanillaLocCache(request))?.get("key")).toBe("original");
    closeVanillaLocCaches();

    const binName = fs.readdirSync(userDataPath).find((entry) => entry.endsWith(".bin"))!;
    const filePath = nodePath.join(userDataPath, binName);
    const corrupted = fs.readFileSync(filePath);
    corrupted[corrupted.length - 1] ^= 1;
    fs.writeFileSync(filePath, corrupted);
    readEntries.mockReturnValue([["key", "rebuilt"] as const]);

    expect((await openOrBuildVanillaLocCache(request))?.get("key")).toBe("rebuilt");
    expect(readEntries).toHaveBeenCalledTimes(2);

    const stampName = fs.readdirSync(userDataPath).find((entry) => entry.endsWith(".bin.id"))!;
    const stamp = JSON.parse(fs.readFileSync(nodePath.join(userDataPath, stampName), "utf8")) as {
      identity: string;
      contentSha256: string;
    };
    expect(stamp.identity).toBe(getVanillaLocCacheIdentity("wh3", [packPath]));
    expect(stamp.contentSha256).toBe(crypto.createHash("sha256").update(fs.readFileSync(filePath)).digest("hex"));
  });

  it("rebuilds a v3 cache even when its identity stamp matches", async () => {
    const { userDataPath, packPath } = makeWorkspace();
    const readEntries = vi.fn(() => [["key", "original"] as const]);
    const request = { userDataPath, game: "wh3", packPaths: [packPath], packSet: fakePackSet(readEntries) };
    expect((await openOrBuildVanillaLocCache(request))?.get("key")).toBe("original");
    closeVanillaLocCaches();

    const binName = fs.readdirSync(userDataPath).find((entry) => entry.endsWith(".bin"))!;
    const filePath = nodePath.join(userDataPath, binName);
    const oldBytes = fs.readFileSync(filePath);
    oldBytes.writeUInt32LE(3, 4);
    fs.writeFileSync(filePath, oldBytes);
    const stampName = fs.readdirSync(userDataPath).find((entry) => entry.endsWith(".bin.id"))!;
    fs.writeFileSync(
      nodePath.join(userDataPath, stampName),
      JSON.stringify({
        identity: getVanillaLocCacheIdentity("wh3", [packPath]),
        contentSha256: crypto.createHash("sha256").update(oldBytes).digest("hex"),
      }),
    );
    readEntries.mockReturnValue([["key", "rebuilt"] as const]);

    expect((await openOrBuildVanillaLocCache(request))?.get("key")).toBe("rebuilt");
    expect(readEntries).toHaveBeenCalledTimes(2);
  });

  it("rebuilds when exact-source proof or file-order fingerprint changes", async () => {
    const { userDataPath, packPath } = makeWorkspace();
    const readEntries = vi.fn(() => [["key", "gui order"] as const]);
    const common = {
      userDataPath,
      game: "wh3",
      packPaths: [packPath],
      sourceFormat: "packCore-exact-loc",
      decoderRevision: "packCore-loc-v1",
    };
    expect(
      (
        await openOrBuildVanillaLocCache({
          ...common,
          orderFingerprint: "gui-order",
          packSet: fakePackSet(readEntries),
        })
      )?.get("key"),
    ).toBe("gui order");
    closeVanillaLocCaches();

    readEntries.mockReturnValue([["key", "pack-index order"] as const]);
    expect(
      (
        await openOrBuildVanillaLocCache({
          ...common,
          orderFingerprint: "pack-index-order",
          packSet: fakePackSet(readEntries),
        })
      )?.get("key"),
    ).toBe("pack-index order");
    closeVanillaLocCaches();

    readEntries.mockReturnValue([["key", "legacy-source"] as const]);
    expect(
      (
        await openOrBuildVanillaLocCache({
          userDataPath,
          game: "wh3",
          packPaths: [packPath],
          orderFingerprint: "pack-index-order",
          packSet: fakePackSet(readEntries),
        })
      )?.get("key"),
    ).toBe("legacy-source");
    expect(readEntries).toHaveBeenCalledTimes(3);
  });
});
