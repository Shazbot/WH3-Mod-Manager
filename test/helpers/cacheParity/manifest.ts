import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";

export interface FixtureManifest {
  version: 1;
  files: Record<string, string>;
}

/** Fail on edited or missing fixtures; manifest hashes are refreshed only after explicit golden generation. */
export const verifyFixtureManifest = (manifestPath: string): void => {
  const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8")) as FixtureManifest;
  const root = path.dirname(manifestPath);
  let changed = false;
  for (const [relativePath, expectedHash] of Object.entries(manifest.files)) {
    const filePath = path.join(root, relativePath);
    const actualHash = createHash("sha256").update(fs.readFileSync(filePath)).digest("hex");
    if (actualHash === expectedHash) continue;
    if (process.env.WHMM_WRITE_CACHE_GOLDENS !== "1") {
      throw new Error(
        `Cache parity fixture hash changed for ${relativePath}: expected ${expectedHash}, got ${actualHash}. ` +
          "Review the change, then set WHMM_WRITE_CACHE_GOLDENS=1 to accept it.",
      );
    }
    manifest.files[relativePath] = actualHash;
    changed = true;
  }
  if (changed) fs.writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`);
};

/** Compare a deterministic normalized result with its checked-in golden, or write it on explicit regeneration. */
export const assertOrRegenerateGolden = <T>(goldenPath: string, actual: T): void => {
  if (process.env.WHMM_WRITE_CACHE_GOLDENS === "1") {
    fs.writeFileSync(goldenPath, `${JSON.stringify(actual, null, 2)}\n`);
    const manifestPath = path.join(path.dirname(path.dirname(path.dirname(goldenPath))), "manifest.json");
    verifyFixtureManifest(manifestPath);
    return;
  }
  const expected = JSON.parse(fs.readFileSync(goldenPath, "utf8")) as T;
  if (JSON.stringify(actual) !== JSON.stringify(expected)) {
    throw new Error(`Cache parity golden mismatch: ${path.relative(process.cwd(), goldenPath)}`);
  }
};
