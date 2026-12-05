import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";

import {
  createNativePatchFlowContribution,
  normalizeNativePatchFlowInputs,
  parseNativePatchFlowTemplate,
} from "../../../src/nativePatches/flowTemplate";
import {
  buildNativePatchLaunchPlan,
  readNativePatchPackEntry,
  type NativePatchPack,
} from "../../../src/nativePatches/planner";
import { readPack } from "../../../src/packFileSerializer";
import { sha256Hex } from "./bytes";
import { listNativePatchFlowTemplates } from "./templatesIpc";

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

/** Names, sizes and mtimes of every file below `folder` (recursive), reduced to a count, a byte total and a hash. */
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

const ZSTD = Buffer.from([0x28, 0xb5, 0x2f, 0xfd]);
const LZ4 = Buffer.from([0x04, 0x22, 0x4d, 0x18]);
const hasMagicNear = (bytes: Buffer, magic: Buffer) => {
  for (let offset = 0; offset <= Math.min(32, bytes.length - 4); offset++) {
    if (bytes.subarray(offset, offset + 4).equals(magic)) return true;
  }
  return false;
};

/** Which codec the stored bytes of a compressed entry use (the first one `decompressNativePatchPayload` would accept). */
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

const indexPack = async (packPath: string, priority: number): Promise<NativePatchPack> => {
  const pack = await readPack(packPath, { skipParsingTables: true, skipSorting: true });
  return {
    path: packPath,
    pack: { path: pack.path, packedFiles: pack.packedFiles },
    priority,
    displayName: path.basename(packPath),
  };
};

const planSummary = async (
  enabledPaths: string[],
  runtime: Parameters<typeof buildNativePatchLaunchPlan>[0]["runtimeContributions"] = [],
) => {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-np-corpus-"));
  try {
    const target = path.join(temp, "Warhammer3.exe");
    fs.writeFileSync(target, "fake target exe for the corpus run");
    const packs: NativePatchPack[] = [];
    for (const [priority, packPath] of enabledPaths.entries()) packs.push(await indexPack(packPath, priority));
    const skipped: unknown[] = [];
    try {
      const plan = await buildNativePatchLaunchPlan({
        runId: "corpus-run",
        targetPath: target,
        enabledPacks: packs,
        runtimeContributions: runtime,
        effectiveContentPacks: packs,
        onSkippedPackage: (notice) =>
          skipped.push({ packageId: notice.packageId, policy: notice.policy, message: notice.message }),
      });
      return {
        outcome: plan ? "plan" : "undefined",
        packages: plan?.packages.map((item) => ({
          id: item.manifest.package.id,
          version: item.manifest.package.version,
          formatVersion: item.manifest.format_version,
          onFailure: item.manifest.on_failure,
          manifestPath: item.manifestPath,
          sourcePackFile: path.basename(item.sourcePackPath),
          sourceModName: item.sourceModName,
          contentHash: item.contentHash,
          manifestJsonSha256: sha256Hex(JSON.stringify(item.manifest)),
          blocks: item.blocks.map((block) => {
            const bytes = Buffer.from(block.bytesBase64, "base64");
            return { id: block.id, size: block.size, sha256: sha256Hex(bytes) };
          }),
        })),
        skipped,
      };
    } catch (error) {
      return { outcome: "error", error: (error as Error).message.split(temp).join("<TMP>"), skipped };
    }
  } finally {
    fs.rmSync(temp, { recursive: true, force: true });
  }
};

/** Everything the corpus golden records (hashes, sizes, ids and codecs only: no copy of mod data). */
export const corpusResults = async () => {
  const wizardPath = path.join(GAME_DATA_FOLDER, "pj_wizard_regiments.pack");
  const flowPath = path.join(GAME_DATA_FOLDER, "target_test_flow.pack");
  const mappingPath = path.join(GAME_DATA_FOLDER, "target_unit_sets_mapping.pack");

  // pj_wizard_regiments: two compressed manifests, which codec each uses, then the plan.
  const wizard = await readPack(wizardPath, { skipParsingTables: true, skipSorting: true });
  const wizardPack = await indexPack(wizardPath, 0);
  const manifests: unknown[] = [];
  for (const entry of wizard.packedFiles.filter((item) => /^whmm_patches[\\/]/i.test(item.name))) {
    const fd = fs.openSync(wizardPath, "r");
    const stored = Buffer.alloc(entry.file_size);
    try {
      fs.readSync(fd, stored, 0, stored.length, entry.start_pos);
    } finally {
      fs.closeSync(fd);
    }
    const decoded = await readNativePatchPackEntry(wizardPack, entry, 8 * 1024 * 1024);
    manifests.push({
      name: entry.name,
      compressed: entry.is_compressed === true,
      storedSize: entry.file_size,
      codec: entry.is_compressed ? detectCodec(stored) : "none",
      decodedSize: decoded.length,
      decodedSha256: sha256Hex(decoded),
    });
  }

  // target_test_flow: the template listing and a terminal contribution with the docs example rows.
  const listing = await listNativePatchFlowTemplates(flowPath);
  const flowIndexed = await indexPack(flowPath, 0);
  const templateEntry = flowIndexed.pack.packedFiles.find((entry) => /\.wh3patchtemplate\.json$/i.test(entry.name))!;
  const template = parseNativePatchFlowTemplate(
    await readNativePatchPackEntry(flowIndexed, templateEntry, 8 * 1024 * 1024),
  );
  const rows = [
    { flag: "example_flag", unit_set: "example_unit_set_a" },
    { flag: "example_flag", unit_set: "example_unit_set_b" },
  ];
  const contribution = Buffer.from(
    JSON.stringify(
      createNativePatchFlowContribution({
        template,
        inputs: normalizeNativePatchFlowInputs(template, {}, { mappings: rows }),
        provenance: {
          sourcePack: "target_unit_sets_mapping.pack",
          flowFile: "whmmflows/target_unit_sets.json",
          nodeId: "node_2",
        },
        payloads: [],
      }),
    ),
  );

  return {
    wizard: { manifests, plan: await planSummary([wizardPath]) },
    flow: {
      templates: JSON.parse(JSON.stringify(listing)) as unknown,
      terminalContributionSha256: sha256Hex(contribution),
      plan: await planSummary(
        [flowPath],
        [
          {
            sourcePackPath: flowPath,
            sourceModName: "target_test_flow",
            fileName: "whmm_patch_contributions/v1/docs.wh3patchcontrib.json",
            bytes: contribution,
          },
        ],
      ),
    },
    mapping: { plan: await planSummary([mappingPath]) },
  };
};
