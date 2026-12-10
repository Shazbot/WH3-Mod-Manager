import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";

import type { OptimizerModules } from "./modules";

/** Synthetic PFH5 packs with their `packHasOptimizableVisuals` answer, game identity digests and file hashes. */

interface PackSpec {
  names: (string | Buffer)[];
  flags?: number[];
  mask?: number;
  deps?: Buffer;
  /** Payload sizes per entry (default 1). */
  sizes?: number[];
  magic?: string;
  fileCount?: number;
  indexSizeDelta?: number;
  depSizeDelta?: number;
  hashBytes?: number;
  payloadTrim?: number;
  trailing?: Buffer;
  rawIndexSuffix?: Buffer;
}

const u32 = (value: number) => {
  const buffer = Buffer.alloc(4);
  buffer.writeUInt32LE(value >>> 0);
  return buffer;
};

export const buildPack = (spec: PackSpec): Buffer => {
  const mask = spec.mask ?? 0;
  const entries = spec.names.map((name, index) =>
    Buffer.concat([
      u32(spec.sizes?.[index] ?? 1),
      mask & 0x40 ? Buffer.alloc(spec.hashBytes ?? 4, 0xab) : Buffer.alloc(0),
      Buffer.from([spec.flags?.[index] ?? 0]),
      typeof name === "string" ? Buffer.from(name, "utf8") : name,
      Buffer.from([0]),
    ]),
  );
  const index = Buffer.concat([...entries, spec.rawIndexSuffix ?? Buffer.alloc(0)]);
  const deps = spec.deps ?? Buffer.alloc(0);
  const header = Buffer.alloc(28);
  header.write(spec.magic ?? "PFH5", 0, "ascii");
  header.writeUInt32LE(mask, 4);
  header.writeUInt32LE(deps.length + (spec.depSizeDelta ?? 0), 12);
  header.writeUInt32LE(spec.fileCount ?? spec.names.length, 16);
  header.writeUInt32LE(index.length + (spec.indexSizeDelta ?? 0), 20);
  const payloadSize = (spec.sizes ?? spec.names.map(() => 1)).reduce((total, size) => total + size, 0) - (spec.payloadTrim ?? 0);
  return Buffer.concat([header, deps, index, Buffer.alloc(Math.max(0, payloadSize), 0x5a), spec.trailing ?? Buffer.alloc(0)]);
};

const VMD = "variantmeshes\\variantmeshdefinitions\\unit.variantmeshdefinition";

interface PackCase {
  name: string;
  bytes?: Buffer;
  /** No file at all. */
  missing?: boolean;
}

const packCases: PackCase[] = [
  { name: "variantmeshdefinition", bytes: buildPack({ names: [VMD] }) },
  { name: "wsmodel upper case", bytes: buildPack({ names: ["Models\\X.WSMODEL"] }) },
  { name: "neither", bytes: buildPack({ names: ["db\\a_tables\\x", "text\\y.loc", "models\\x.rigid_model_v2"] }) },
  { name: "no files", bytes: buildPack({ names: [] }) },
  { name: "wrong magic PFH4", bytes: buildPack({ names: [VMD], magic: "PFH4" }) },
  { name: "lower-case magic", bytes: buildPack({ names: [VMD], magic: "pfh5" }) },
  { name: "empty file", bytes: Buffer.alloc(0) },
  { name: "truncated header", bytes: buildPack({ names: [VMD] }).subarray(0, 10) },
  { name: "header only, index region past the end", bytes: buildPack({ names: [VMD] }).subarray(0, 28) },
  { name: "compression flag 1", bytes: buildPack({ names: [VMD], flags: [1] }) },
  { name: "compression flag 2 is accepted", bytes: buildPack({ names: [VMD], flags: [2] }) },
  { name: "compression flag 255 is accepted", bytes: buildPack({ names: ["a.txt", VMD], flags: [255, 7] }) },
  { name: "empty file name is accepted", bytes: buildPack({ names: ["", VMD] }) },
  { name: "unterminated dependency block is never read", bytes: buildPack({ names: [VMD], deps: Buffer.from("dep_without_nul") }) },
  { name: "dependency block with names", bytes: buildPack({ names: [VMD], deps: Buffer.from("other.pack\0third.pack\0") }) },
  { name: "filename hash mask 0x40", bytes: buildPack({ names: ["a.txt", VMD], mask: 0x40 }) },
  { name: "filename hash mask with a truncated hash", bytes: buildPack({ names: [VMD], mask: 0x40, hashBytes: 2 }) },
  { name: "other mask bits do not matter", bytes: buildPack({ names: [VMD], mask: 0x1 | 0x80 }) },
  { name: "payload past the end of the file", bytes: buildPack({ names: [VMD], sizes: [10], payloadTrim: 1 }) },
  { name: "payload exactly at the end", bytes: buildPack({ names: [VMD], sizes: [10] }) },
  { name: "bytes after the last payload are never read", bytes: buildPack({ names: [VMD], trailing: Buffer.from("trailing garbage") }) },
  { name: "unparsed bytes at the end of the index", bytes: buildPack({ names: [VMD], rawIndexSuffix: Buffer.from([1, 2, 3]) }) },
  { name: "file count larger than the index", bytes: buildPack({ names: [VMD], fileCount: 2 }) },
  { name: "file count smaller than the index", bytes: buildPack({ names: [VMD, "a"], fileCount: 1 }) },
  { name: "index size larger than the file", bytes: buildPack({ names: [VMD], indexSizeDelta: 5000 }) },
  { name: "dependency size larger than the file", bytes: buildPack({ names: [VMD], depSizeDelta: 5000 }) },
  { name: "invalid utf-8 name still ends with .wsmodel", bytes: buildPack({ names: [Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from(".wsmodel")])] }) },
  { name: "suffix with a trailing space", bytes: buildPack({ names: ["x.wsmodel "] }) },
  { name: "longer extension does not match", bytes: buildPack({ names: ["x.variantmeshdefinition.bak", "y.wsmodel2"] }) },
  { name: "second entry matches", bytes: buildPack({ names: ["a", "b", "c.wsmodel"] }) },
  { name: "dot-only names", bytes: buildPack({ names: [".wsmodel"] }) },
  { name: "unicode name", bytes: buildPack({ names: ["models\\日本\\Ünï.WsModel"] }) },
  { name: "entry size above 2 GiB runs past the end", bytes: buildPack({ names: [VMD], sizes: [1], payloadTrim: 0 }).map((byte, position) => (position === 28 + 3 ? 0x80 : byte)) as unknown as Buffer },
  { name: "missing file", missing: true },
];

const identityCases = [
  { name: "no packs", files: [] as { name: string; size: number; mtimeMs: number; dir?: string }[], missing: [] as string[] },
  { name: "one pack", files: [{ name: "data.pack", size: 10, mtimeMs: 1700000000000 }], missing: [] },
  {
    name: "order does not matter, names are lower-cased",
    files: [
      { name: "Zeta.PACK", size: 5, mtimeMs: 1700000001000 },
      { name: "alpha.pack", size: 7, mtimeMs: 1700000002000 },
    ],
    missing: [],
  },
  {
    name: "same basename in two folders",
    files: [
      { name: "same.pack", size: 3, mtimeMs: 1700000003000, dir: "a" },
      { name: "same.pack", size: 3, mtimeMs: 1700000003000, dir: "b" },
    ],
    missing: [],
  },
  { name: "unicode and spaces", files: [{ name: "Ünï Çödé 日本.pack", size: 11, mtimeMs: 1700000004000 }], missing: [] },
  { name: "a missing pack is keyed by its path", files: [{ name: "here.pack", size: 1, mtimeMs: 1700000005000 }], missing: ["Z:\\s20-does-not-exist\\Gone.PACK"] },
  { name: "empty file", files: [{ name: "empty.pack", size: 0, mtimeMs: 1700000006000 }], missing: [] },
];

const hashCases = [
  { name: "empty", bytes: { repeat: 0, size: 0 } },
  { name: "abc", text: "abc" },
  { name: "200000 bytes across chunk boundaries", bytes: { repeat: 0x61, size: 200000 } },
  { name: "65536 bytes", bytes: { repeat: 0x00, size: 65536 } },
  { name: "unicode text", text: "Ünï Çödé 日本語 \u2028" },
];

export const generateInspection = async (modules: OptimizerModules) => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-s20-inspect-"));
  try {
    const packs = [];
    for (const [index, item] of packCases.entries()) {
      const file = path.join(directory, `pack-${index}.pack`);
      if (item.bytes) fs.writeFileSync(file, item.bytes);
      packs.push({
        name: item.name,
        ...(item.bytes ? { hex: Buffer.from(item.bytes).toString("hex") } : { missing: true }),
        expectOptimizable: await modules.packInspection.packHasOptimizableVisuals(file),
      });
    }

    const identities = [];
    for (const [caseIndex, item] of identityCases.entries()) {
      const paths: string[] = [];
      for (const file of item.files) {
        const folder = path.join(directory, `identity-${caseIndex}`, file.dir ?? "");
        fs.mkdirSync(folder, { recursive: true });
        const full = path.join(folder, file.name);
        fs.writeFileSync(full, Buffer.alloc(file.size, 1));
        fs.utimesSync(full, file.mtimeMs / 1000, file.mtimeMs / 1000);
        paths.push(full);
      }
      paths.push(...item.missing);
      identities.push({
        name: item.name,
        files: item.files,
        missing: item.missing,
        expect: await modules.packInspection.computeGameIdentity(paths),
      });
    }

    const hashes = [];
    for (const [index, item] of hashCases.entries()) {
      const file = path.join(directory, `hash-${index}.bin`);
      const bytes = "text" in item ? Buffer.from(item.text as string, "utf8") : Buffer.alloc(item.bytes!.size, item.bytes!.repeat);
      fs.writeFileSync(file, bytes);
      const actual = await modules.packInspection.hashFileSha256(file);
      if (actual !== createHash("sha256").update(bytes).digest("hex")) throw new Error("hashFileSha256 is not sha256");
      hashes.push({ ...item, expect: actual });
    }

    return {
      description:
        "packHasOptimizableVisuals on synthetic PFH5 bytes (hex), computeGameIdentity (files with Buffer.alloc(size, 1) and the given integer-ms mtime; `missing` paths are passed verbatim), hashFileSha256.",
      packs,
      identities,
      hashes,
    };
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
};
