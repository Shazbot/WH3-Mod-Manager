import { afterEach, describe, expect, it } from "vitest";
import * as fs from "fs";
import * as nodePath from "path";
import * as os from "os";

import { canonicalizeExistingPath, getCanonicalFileIdentity } from "../src/vanillaCacheIdentity";

let temporaryDirectory: string | undefined;

afterEach(() => {
  if (temporaryDirectory) fs.rmSync(temporaryDirectory, { recursive: true, force: true });
  temporaryDirectory = undefined;
});

describe("canonical cache source identity", () => {
  it("resolves existing files and preserves bigint stat identity as decimal values", () => {
    temporaryDirectory = fs.mkdtempSync(nodePath.join(os.tmpdir(), "whmm-cache-identity-"));
    const sourcePath = nodePath.join(temporaryDirectory, "source.pack");
    fs.writeFileSync(sourcePath, "source bytes");
    const linkPath = nodePath.join(temporaryDirectory, "source-link.pack");
    const source = getCanonicalFileIdentity(sourcePath)!;
    const sourceStats = fs.statSync(sourcePath, { bigint: true });
    const recipeA = fs.statSync(sourcePath).mtimeMs;
    const expectedRecipeA =
      Number(sourceStats.mtimeNs / 1_000_000_000n) * 1_000 + Number(sourceStats.mtimeNs % 1_000_000_000n) / 1_000_000;
    expect(source).toMatchObject({
      path: fs.realpathSync.native(sourcePath),
      size: BigInt(Buffer.byteLength("source bytes")),
      mtimeMs: Number(sourceStats.mtimeNs) / 1_000_000,
      mtimeNs: sourceStats.mtimeNs,
      ctimeNs: sourceStats.ctimeNs,
      dev: sourceStats.dev,
      ino: sourceStats.ino,
    });
    expect(recipeA).toBe(expectedRecipeA);
    try {
      fs.symlinkSync(sourcePath, linkPath);
    } catch {
      expect(canonicalizeExistingPath(sourcePath)).toBe(source.path);
      expect(source.size).toBe(BigInt(Buffer.byteLength("source bytes")));
      return;
    }
    const linkedSource = getCanonicalFileIdentity(linkPath)!;
    expect(canonicalizeExistingPath(linkPath)).toBe(source.path);
    expect(linkedSource).toEqual(source);
    expect(linkedSource.mtimeNs.toString(10)).toMatch(/^\d+$/);
    expect(linkedSource.ctimeNs.toString(10)).toMatch(/^\d+$/);
    expect(linkedSource.dev.toString(10)).toMatch(/^\d+$/);
    expect(linkedSource.ino.toString(10)).toMatch(/^\d+$/);
  });

  it("keeps Node's fractional-millisecond stat recipes distinct and live", () => {
    temporaryDirectory = fs.mkdtempSync(nodePath.join(os.tmpdir(), "whmm-cache-identity-fractional-"));
    const sourcePath = nodePath.join(temporaryDirectory, "fractional.pack");
    fs.writeFileSync(sourcePath, "fractional bytes");
    const fractionalMtimeNs = 1_700_000_000_123_456_789n;
    fs.utimesSync(sourcePath, Number(fractionalMtimeNs) / 1e9, Number(fractionalMtimeNs) / 1e9);

    const stats = fs.statSync(sourcePath, { bigint: true });
    const identity = getCanonicalFileIdentity(sourcePath)!;
    const recipeA = fs.statSync(sourcePath).mtimeMs;
    const expectedRecipeA =
      Number(stats.mtimeNs / 1_000_000_000n) * 1_000 + Number(stats.mtimeNs % 1_000_000_000n) / 1_000_000;
    expect(identity.path).toBe(fs.realpathSync.native(sourcePath));
    expect(identity.size).toBe(stats.size);
    expect(identity.mtimeNs).toBe(stats.mtimeNs);
    expect(identity.ctimeNs).toBe(stats.ctimeNs);
    expect(identity.dev).toBe(stats.dev);
    expect(identity.ino).toBe(stats.ino);
    expect(identity.mtimeMs).toBe(Number(stats.mtimeNs) / 1_000_000);
    expect(recipeA).toBe(expectedRecipeA);
    expect(stats.mtimeNs % 1_000_000n).not.toBe(0n);
  });
});
