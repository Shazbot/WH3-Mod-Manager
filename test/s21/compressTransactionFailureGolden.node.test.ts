import * as fs from "node:fs";
import * as nodePath from "node:path";
import { tmpdir } from "node:os";
import { createHash } from "node:crypto";
import { afterEach, describe, expect, it, vi } from "vitest";
import { analyzeCompressionPacks, clearCompressionAnalysisCacheForTests } from "../../src/compressionAnalysis/analyzer";
import { compressAnalyzedPack } from "../../src/compressionAnalysis/compressor";
import { getNativeBinding } from "../../src/native/loader";
import { compressEntries, makePFH5Pack } from "../helpers/compressionPacks";

const binding = getNativeBinding();
const fixture = JSON.parse(
  fs.readFileSync(nodePath.join(__dirname, "../fixtures/s21CompressTransactionFailureGolden.json"), "utf8"),
) as {
  replacementFailure: {
    error: string;
    sourceRestored: boolean;
    backupContainsOriginal: boolean;
    temporaryFiles: string[];
  };
  temporaryCreationFailure: {
    error: string;
    sourceRestored: boolean;
    temporaryFiles: string[];
    backupFiles: string[];
  };
  rollbackRenameFallback: {
    error: string;
    sourceRestored: boolean;
    rollbackFiles: string[];
    temporaryFiles: string[];
  };
  rollbackPreservedAfterRestoreFailure: {
    errorPrefix: string;
    targetAbsent: boolean;
    rollbackCount: number;
    temporaryFiles: string[];
  };
};
const roots: string[] = [];

afterEach(() => {
  vi.restoreAllMocks();
  clearCompressionAnalysisCacheForTests();
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

describe.skipIf(!binding)("S21 compression transaction failure golden", () => {
  it("restores the original after persistent backup creation and final replacement failure", async () => {
    const root = fs.mkdtempSync(nodePath.join(tmpdir(), "whmm-s21-transaction-"));
    roots.push(root);
    const packPath = nodePath.join(root, "sample.pack");
    const original = makePFH5Pack(compressEntries());
    fs.writeFileSync(packPath, original);
    const analysis = (await analyzeCompressionPacks([packPath])).packs[0];
    const backupPath = nodePath.join(root, "whmm_backups", "sample.2026-12-11T00-00-00-000Z.pack");
    const copyFile = fs.promises.copyFile.bind(fs.promises);
    vi.spyOn(fs.promises, "copyFile").mockImplementation(async (source, destination, mode) => {
      if (String(source).includes(".whmm-compress-") && String(destination) === packPath) {
        throw new Error(fixture.replacementFailure.error);
      }
      return copyFile(source, destination, mode);
    });

    const result = await compressAnalyzedPack(packPath, analysis, root, true, {
      now: () => new Date("2026-12-11T00:00:00.000Z"),
    });
    const sourceSha = createHash("sha256").update(fs.readFileSync(packPath)).digest("hex");
    const backupSha = createHash("sha256").update(fs.readFileSync(backupPath)).digest("hex");
    const originalSha = createHash("sha256").update(original).digest("hex");
    const temporaryFiles = fs.readdirSync(root).filter((name) => name.includes("whmm-compress"));

    expect(result).toMatchObject({ success: false, backupPath, error: fixture.replacementFailure.error });
    expect(sourceSha === originalSha).toBe(fixture.replacementFailure.sourceRestored);
    expect(backupSha === originalSha).toBe(fixture.replacementFailure.backupContainsOriginal);
    expect(temporaryFiles).toEqual(fixture.replacementFailure.temporaryFiles);
    expect(fs.readdirSync(nodePath.dirname(backupPath))).toEqual([nodePath.basename(backupPath)]);
  });

  it("leaves only the untouched source when temporary-file creation fails", async () => {
    const root = fs.mkdtempSync(nodePath.join(tmpdir(), "whmm-s21-temp-failure-"));
    roots.push(root);
    const packPath = nodePath.join(root, "sample.pack");
    const original = makePFH5Pack(compressEntries());
    fs.writeFileSync(packPath, original);
    const analysis = (await analyzeCompressionPacks([packPath])).packs[0];
    const open = fs.promises.open.bind(fs.promises);
    vi.spyOn(fs.promises, "open").mockImplementation(async (filePath, ...args) => {
      if (String(filePath).includes(".whmm-compress-")) throw new Error(fixture.temporaryCreationFailure.error);
      return open(filePath, ...args);
    });

    const result = await compressAnalyzedPack(packPath, analysis, root, true, {
      now: () => new Date("2026-12-11T00:00:00.000Z"),
    });

    expect(result).toMatchObject({ success: false, error: fixture.temporaryCreationFailure.error });
    expect(fs.readFileSync(packPath).equals(original)).toBe(fixture.temporaryCreationFailure.sourceRestored);
    expect(fs.readdirSync(root).filter((name) => name.includes("whmm-compress"))).toEqual(fixture.temporaryCreationFailure.temporaryFiles);
    expect(fs.existsSync(nodePath.join(root, "whmm_backups"))).toBe(false);
    expect(fs.readdirSync(root).filter((name) => name.includes("backup"))).toEqual(fixture.temporaryCreationFailure.backupFiles);
  });

  it("uses the rollback copy fallback when both replacement and rollback rename fail", async () => {
    const root = fs.mkdtempSync(nodePath.join(tmpdir(), "whmm-s21-rollback-fallback-"));
    roots.push(root);
    const packPath = nodePath.join(root, "sample.pack");
    const original = makePFH5Pack(compressEntries());
    fs.writeFileSync(packPath, original);
    const analysis = (await analyzeCompressionPacks([packPath])).packs[0];
    const rename = fs.promises.rename.bind(fs.promises);
    let renameCount = 0;
    vi.spyOn(fs.promises, "rename").mockImplementation(async (from, to) => {
      renameCount++;
      if (renameCount === 2 || renameCount === 3) throw new Error(fixture.rollbackRenameFallback.error);
      return rename(from, to);
    });

    const result = await compressAnalyzedPack(packPath, analysis, root, true, { createBackup: false });

    expect(result).toMatchObject({ success: false, error: fixture.rollbackRenameFallback.error });
    expect(fs.readFileSync(packPath).equals(original)).toBe(fixture.rollbackRenameFallback.sourceRestored);
    expect(fs.readdirSync(root).filter((name) => name.includes("whmm-staging-rollback"))).toEqual(fixture.rollbackRenameFallback.rollbackFiles);
    expect(fs.readdirSync(root).filter((name) => name.includes("whmm-compress"))).toEqual(fixture.rollbackRenameFallback.temporaryFiles);
  });

  it("preserves the rollback file when both restoration strategies fail", async () => {
    const root = fs.mkdtempSync(nodePath.join(tmpdir(), "whmm-s21-rollback-preserved-"));
    roots.push(root);
    const packPath = nodePath.join(root, "sample.pack");
    const original = makePFH5Pack(compressEntries());
    fs.writeFileSync(packPath, original);
    const analysis = (await analyzeCompressionPacks([packPath])).packs[0];
    const rename = fs.promises.rename.bind(fs.promises);
    const copyFile = fs.promises.copyFile.bind(fs.promises);
    let renameCount = 0;
    vi.spyOn(fs.promises, "rename").mockImplementation(async (from, to) => {
      renameCount++;
      if (renameCount === 2) throw new Error("Injected replacement blocked");
      if (renameCount === 3) throw new Error("Injected restore rename blocked");
      return rename(from, to);
    });
    vi.spyOn(fs.promises, "copyFile").mockImplementation(async (from, to, mode) => {
      if (String(from).includes("whmm-staging-rollback")) throw new Error("Injected restore copy blocked");
      return copyFile(from, to, mode);
    });

    const result = await compressAnalyzedPack(packPath, analysis, root, true, { createBackup: false });
    const rollbackFiles = fs.readdirSync(root).filter((name) => name.includes("whmm-staging-rollback"));
    const temporaryFiles = fs.readdirSync(root).filter((name) => name.includes("whmm-compress"));

    expect(result.success).toBe(false);
    expect(result.success ? "" : result.error).toContain(fixture.rollbackPreservedAfterRestoreFailure.errorPrefix);
    expect(fs.existsSync(packPath)).toBe(!fixture.rollbackPreservedAfterRestoreFailure.targetAbsent);
    expect(rollbackFiles).toHaveLength(fixture.rollbackPreservedAfterRestoreFailure.rollbackCount);
    expect(temporaryFiles).toEqual(fixture.rollbackPreservedAfterRestoreFailure.temporaryFiles);
    expect(fs.readFileSync(nodePath.join(root, rollbackFiles[0])).equals(original)).toBe(true);
  });
});
