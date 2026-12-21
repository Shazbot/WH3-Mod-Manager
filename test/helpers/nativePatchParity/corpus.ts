import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";

import { createMainCommands } from "../../../src/backend/main";
import { readPack } from "../../../src/packFileSerializer";

const sha256Hex = (value: Uint8Array | string): string => createHash("sha256").update(value).digest("hex");

/** Opt-in real corpus: set WHMM_NATIVE_PATCH_CORPUS=1. Everything is read in place and read only. */
export const corpusEnabled = (): boolean => process.env.WHMM_NATIVE_PATCH_CORPUS === "1";

export const GAME_DATA_FOLDER = "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
export const APP_DATA_FOLDER = (): string => path.join(process.env.APPDATA ?? "", "wh3mm");
export const CORPUS_PACKS = [
  "pj_wizard_regiments.pack",
  "target_test_flow.pack",
  "target_unit_sets_mapping.pack",
] as const;

export interface InputFingerprint {
  name: string;
  size: number;
  sha256: string;
  mtime: string;
}

export const fingerprintOf = (name: string): InputFingerprint => {
  const target = path.join(GAME_DATA_FOLDER, name);
  const stat = fs.statSync(target);
  return { name, size: stat.size, sha256: sha256Hex(fs.readFileSync(target)), mtime: stat.mtime.toISOString() };
};

export interface TreeListing {
  files: number;
  bytes: number;
  /** SHA-256 of the sorted (relative path, size, mtimeMs) lines. */
  sha256: string;
}

/** Names, sizes and mtimes of every file below `folder`, reduced to a count, a byte total and a hash. */
export const listTree = (folder: string): TreeListing => {
  const lines: string[] = [];
  let bytes = 0;
  const walk = (current: string) => {
    let entries: fs.Dirent[];
    try {
      entries = fs.readdirSync(current, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      const full = path.join(current, entry.name);
      if (entry.isDirectory()) walk(full);
      else {
        try {
          const stat = fs.statSync(full);
          bytes += stat.size;
          lines.push(`${path.relative(folder, full).toLowerCase()}\t${stat.size}\t${stat.mtimeMs}`);
        } catch {
          lines.push(`${path.relative(folder, full).toLowerCase()}\tunreadable`);
        }
      }
    }
  };
  if (fs.existsSync(folder)) walk(folder);
  lines.sort();
  return { files: lines.length, bytes, sha256: createHash("sha256").update(lines.join("\n")).digest("hex") };
};

const planSummary = async (enabledPaths: string[]) => {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-np-corpus-"));
  try {
    const target = path.join(temp, "Warhammer3.exe");
    fs.writeFileSync(target, "fake target exe for the corpus run");
    const packs = enabledPaths.map((packPath, priority) => ({
      path: packPath,
      priority,
      displayName: path.basename(packPath),
    }));
    const result = await createMainCommands().nativePatchesInspectPlan({
      runId: "corpus-run",
      targetPath: target,
      packs,
      effective: packs,
      runtimeContributions: [],
    });
    const skipped = result.notices.map((notice) => ({
      packageId: notice.packageId,
      policy: notice.policy,
      message: notice.message,
    }));
    if (result.error) {
      return {
        outcome: "error",
        error: result.error.message.split(temp).join("<TMP>"),
        skipped,
      };
    }
    return {
      outcome: result.plan ? "plan" : "undefined",
      packages: result.plan?.packages.map((item) => {
        const manifest = JSON.parse(item.manifestJson) as {
          package: { id: string; version: string };
          format_version: number;
          on_failure?: string;
        };
        return {
          id: manifest.package.id,
          version: manifest.package.version,
          formatVersion: manifest.format_version,
          onFailure: manifest.on_failure,
          manifestPath: item.manifestPath,
          sourcePackFile: path.basename(item.sourcePackPath),
          sourceModName: item.sourceModName,
          contentHash: item.contentHash,
          manifestJsonSha256: item.manifestJsonSha256,
          blocks: item.blocks.map((block) => ({ id: block.id, size: block.size, sha256: block.sha256 })),
        };
      }),
      skipped,
    };
  } finally {
    fs.rmSync(temp, { recursive: true, force: true });
  }
};

/** Everything the corpus golden records, without copying mod data. */
export const corpusResults = async () => {
  const wizardPath = path.join(GAME_DATA_FOLDER, "pj_wizard_regiments.pack");
  const flowPath = path.join(GAME_DATA_FOLDER, "target_test_flow.pack");
  const mappingPath = path.join(GAME_DATA_FOLDER, "target_unit_sets_mapping.pack");
  const commands = createMainCommands();
  const wizard = await readPack(wizardPath, { skipParsingTables: true, skipSorting: true });
  const manifests: unknown[] = [];
  for (const entry of wizard.packedFiles.filter((item) => /^whmm_patches[\\/]/i.test(item.name))) {
    const decoded = await commands.nativePatchesDecodeEntry({
      packPath: wizardPath,
      entry: {
        name: entry.name,
        file_size: entry.file_size,
        start_pos: entry.start_pos,
        is_compressed: entry.is_compressed === true,
      },
      maxDecodedBytes: 8 * 1024 * 1024,
    });
    if (!decoded.ok) throw new Error(decoded.error ?? `Could not decode ${entry.name}`);
    const fd = fs.openSync(wizardPath, "r");
    const stored = Buffer.alloc(entry.file_size);
    try {
      fs.readSync(fd, stored, 0, stored.length, entry.start_pos);
    } finally {
      fs.closeSync(fd);
    }
    manifests.push({
      name: entry.name,
      compressed: entry.is_compressed === true,
      storedSize: entry.file_size,
      codec: entry.is_compressed ? detectCodec(stored) : "none",
      decodedSize: decoded.length,
      decodedSha256: decoded.sha256,
    });
  }
  const listing = await commands.nativePatchesListFlowTemplates({ packPath: flowPath, game: "wh3" });
  return {
    wizard: { manifests, plan: await planSummary([wizardPath]) },
    flow: { templates: listing.result, plan: await planSummary([flowPath]) },
    mapping: { plan: await planSummary([mappingPath]) },
  };
};

const ZSTD = Buffer.from([0x28, 0xb5, 0x2f, 0xfd]);
const LZ4 = Buffer.from([0x04, 0x22, 0x4d, 0x18]);
const hasMagicNear = (bytes: Buffer, magic: Buffer) => {
  for (let offset = 0; offset <= Math.min(32, bytes.length - 4); offset++) {
    if (bytes.subarray(offset, offset + 4).equals(magic)) return true;
  }
  return false;
};

/** Which codec the stored bytes of a compressed entry use (the first one Rust accepts). */
export const detectCodec = (stored: Buffer): string => {
  if (hasMagicNear(stored, ZSTD)) return "zstd";
  if (hasMagicNear(stored, LZ4)) return "lz4-frame";
  for (const offset of [4, 0, 8, 12, 16]) {
    if (offset >= stored.length) continue;
    for (const [label, inflate] of [
      ["inflate-raw", zlib.inflateRawSync],
      ["inflate-zlib", zlib.inflateSync],
    ] as const) {
      try {
        inflate(stored.subarray(offset));
        return `${label}@${offset}`;
      } catch {
        // try the next form
      }
    }
  }
  return "unknown";
};
