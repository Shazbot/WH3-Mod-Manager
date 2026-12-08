// A synthetic world for the Visuals session (S17-0): the DB and loc packs of `visualsUnitsWorld` (so `visuals_units`
// opens a session) plus vanilla file packs (`data.pack`, `variants.pack`, `variants2.pack`, `variants_dds.pack`) and
// mods named `!!a`, `!a` and `b`, built to exercise every rule of the file list, resolver, catalog, extract, hover
// and the Unit Viewer helpers: priority overrides, case and non-ASCII names, text encodings, XML edge cases (vanilla
// has none), compressed payloads, a damaged mod pack, DDS of every supported and unsupported class, `.bin` / `.anim`.
// Files are written with `compressionPacks.makePFH5Pack`; nothing here depends on a game install.
import * as fs from "node:fs";
import * as path from "node:path";
import { getNativeBinding } from "../../src/native/loader";
import { makePFH5Pack, type TestPackEntry } from "./compressionPacks";
import { buildVisualsWorld, type SchemaFor, type VisualsWorld } from "./visualsUnitsWorld";

export const VMD = "variantmeshes\\variantmeshdefinitions\\";
export const MODELS = "variantmeshes\\wm_models\\";
export const PARTS = "variantmeshes\\wm_parts\\";
export const TEX = "variantmeshes\\wm_tex\\";
export const BIN = "animations\\database\\battle\\bin\\";
export const SKEL = "animations\\skeletons\\";

export const VANILLA_PACK_NAMES = [
  "db.pack",
  "local_en.pack",
  "data.pack",
  "variants.pack",
  "variants2.pack",
  "variants_dds.pack",
];
/** Mods by role; the file names carry the sort order: `!!a` < `!a` < `b` (char codes), then `z_trunc`. */
export const MOD_FILES = { a2: "!!a.pack", a1: "!a.pack", b: "b.pack", trunc: "z_trunc.pack", late: "late.pack" };

// ---- deterministic bytes -------------------------------------------------------------------------------------------
const prng = (seed: number) => {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
};
export const randomBytes = (seed: number, length: number): Buffer => {
  const next = prng(seed);
  const out = Buffer.alloc(length);
  for (let index = 0; index < length; index++) out[index] = Math.floor(next() * 256);
  return out;
};

// ---- XML documents -------------------------------------------------------------------------------------------------
const text = (value: string) => Buffer.from(value, "utf8");
const utf16 = (value: string) => Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from(value, "utf16le")]);
const utf8Bom = (value: string) => Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from(value, "utf8")]);

/** A vmd whose slot name and model carry the pack it lives in, so the winner of a resolve is visible in its text. */
const vmdFrom = (source: string, extra = "") =>
  text(
    `<VARIANT_MESH>\r\n  <SLOT name="body_${source}">\r\n    <VARIANT_MESH model="${PARTS}body_${source}.rigid_model_v2" />\r\n` +
      `    <VARIANT_MESH_REFERENCE definition="${VMD}wm_child.variantmeshdefinition" />\r\n  </SLOT>\r\n${extra}</VARIANT_MESH>\r\n`,
  );

const wsmodel = (geometry: string, materials: string[]) =>
  text(
    `<model>\n  <geometry>${geometry}</geometry>\n${materials.map((material) => `  <material>${material}</material>\n`).join("")}</model>\n`,
  );
const material = (base?: string, mask?: string, other?: string) =>
  text(
    `<material><textures>` +
      (base ? `<texture><slot version="2">t_xml_base_colour</slot><source>${base}</source></texture>` : "") +
      (mask ? `<texture><slot version="2">t_xml_mask</slot><source>${mask}</source></texture>` : "") +
      (other ? `<texture><slot version="2">t_xml_normal</slot><source>${other}</source></texture>` : "") +
      `</textures></material>`,
  );

// ---- twAnim bin and skeletons -------------------------------------------------------------------------------------
const u32 = (value: number) => [value & 0xff, (value >> 8) & 0xff, (value >> 16) & 0xff, value >>> 24];
const lengthPrefixed = (value: string) => [value.length & 0xff, value.length >> 8, ...Buffer.from(value, "latin1")];
const binEntry = (slot: number, clip: string, metadata = "") => [
  ...u32(slot),
  ...new Array(13).fill(0),
  ...u32(1),
  ...lengthPrefixed(clip),
  ...lengthPrefixed(metadata),
  ...lengthPrefixed(""),
];
/** Version 4 has five header strings, version 2 four; both then two flag bytes and the entry count. */
const bin = (version: 4 | 2, entries: number[][]) =>
  Buffer.from([
    ...u32(version),
    ...(version === 4 ? u32(3) : []),
    ...(version === 4 ? ["name", "", "", "humanoid03", ""] : ["name", "", "", "humanoid03"]).flatMap(lengthPrefixed),
    0,
    0,
    ...u32(entries.length),
    ...entries.flat(),
  ]);

const writer = () => {
  const bytes: number[] = [];
  const view = new DataView(new ArrayBuffer(4));
  const self = {
    bytes,
    u32: (value: number) => {
      view.setUint32(0, value, true);
      bytes.push(...new Uint8Array(view.buffer));
    },
    i32: (value: number) => {
      view.setInt32(0, value, true);
      bytes.push(...new Uint8Array(view.buffer));
    },
    f32: (value: number) => {
      view.setFloat32(0, value, true);
      bytes.push(...new Uint8Array(view.buffer));
    },
    i16: (value: number) => {
      view.setInt16(0, value, true);
      bytes.push(...new Uint8Array(view.buffer.slice(0, 2)));
    },
    i8: (value: number) => bytes.push(value & 0xff),
    str: (value: string) => {
      self.i16(value.length);
      for (const char of value) bytes.push(char.charCodeAt(0));
    },
  };
  return self;
};
const skeletonHeader = (w: ReturnType<typeof writer>, version: number, bones: Array<[string, number]>) => {
  w.u32(version);
  w.u32(1);
  w.f32(20);
  w.str("skel");
  if (version > 6) w.u32(0);
  w.f32(0.1);
  w.u32(bones.length);
  for (const [name, parent] of bones) {
    w.str(name);
    w.i32(parent);
  }
};
const BONES: Array<[string, number]> = [
  ["root", -1],
  ["spine", 0],
  ["ap_crewposition_1", 1],
];
/** Version 8 with a static frame (as in twAnimSkeleton.node.test.ts). */
const skeletonV8 = () => {
  const w = writer();
  skeletonHeader(w, 8, BONES.slice(0, 2));
  w.u32(0);
  w.u32(1);
  w.i8(-12);
  w.i8(-12);
  w.i8(-8);
  w.i8(-8);
  w.u32(0);
  w.u32(0);
  w.u32(2);
  w.u32(2);
  for (const value of [0, 0, 1, 1, 2, 3]) w.f32(value);
  for (const value of [0, 0, 0, 32767, 0, 32767, 0, 0]) w.i16(value);
  w.u32(0);
  w.u32(0);
  w.u32(0);
  return Buffer.from(w.bytes);
};
/** Versions 4-7: maps, an optional static frame (v7) and a dynamic frame. */
const skeletonLegacy = (version: 6 | 7) => {
  const w = writer();
  skeletonHeader(w, version, BONES);
  for (const value of [10000, 0, -1]) w.i32(value);
  for (const value of [10000, 0, 10001]) w.i32(value);
  if (version === 7) {
    w.u32(1);
    w.u32(2);
    for (const value of [1, 2, 3]) w.f32(value);
    for (const value of [0, 0, 0, 32767, 16000, 16000, 16000, 16000]) w.i16(value);
  }
  w.i32(1);
  w.i32(1);
  w.i32(1);
  for (const value of [4, 5, 6]) w.f32(value);
  for (const value of [32767, 0, 0, 0]) w.i16(value);
  return Buffer.from(w.bytes);
};

// ---- DDS ----------------------------------------------------------------------------------------------------------
interface DdsSpec {
  width: number;
  height: number;
  mips: number;
  /** DX10 DXGI code, or a legacy four-character code. */
  dxgi?: number;
  fourCc?: string;
  blockBytes?: number;
  /** Uncompressed RGB(A): bits per pixel. */
  rgbBits?: number;
  volumeDepth?: number;
  seed: number;
  /** Keep only this many bytes of the whole file. */
  cut?: number;
}
export const buildDds = (spec: DdsSpec): Buffer => {
  const header = Buffer.alloc(128);
  header.write("DDS ", 0, "ascii");
  header.writeUInt32LE(124, 4);
  header.writeUInt32LE(0x1007 | (spec.mips > 1 ? 0x20000 : 0), 8);
  header.writeUInt32LE(spec.height, 12);
  header.writeUInt32LE(spec.width, 16);
  header.writeUInt32LE(spec.volumeDepth ?? 0, 24);
  header.writeUInt32LE(spec.mips, 28);
  header.writeUInt32LE(32, 76);
  if (spec.rgbBits) {
    header.writeUInt32LE(0x41, 80);
    header.writeUInt32LE(spec.rgbBits, 88);
    header.writeUInt32LE(0xff0000, 92);
    header.writeUInt32LE(0xff00, 96);
    header.writeUInt32LE(0xff, 100);
    header.writeUInt32LE(0xff000000, 104);
  } else {
    header.writeUInt32LE(4, 80);
    header.write(spec.dxgi ? "DX10" : (spec.fourCc ?? "DXT1"), 84, "ascii");
  }
  header.writeUInt32LE(0x1000 | (spec.mips > 1 ? 0x400008 : 0), 108);
  if (spec.volumeDepth) header.writeUInt32LE(0x200000, 112);
  const parts: Buffer[] = [header];
  if (spec.dxgi) {
    const dx10 = Buffer.alloc(20);
    dx10.writeUInt32LE(spec.dxgi, 0);
    dx10.writeUInt32LE(3, 4);
    dx10.writeUInt32LE(1, 12);
    parts.push(dx10);
  }
  let payload = 0;
  for (let level = 0; level < spec.mips; level++) {
    const w = Math.max(1, spec.width >> level);
    const h = Math.max(1, spec.height >> level);
    const d = Math.max(1, (spec.volumeDepth ?? 1) >> level);
    payload += spec.rgbBits
      ? Math.ceil((w * spec.rgbBits) / 8) * h * d
      : Math.max(1, Math.ceil(w / 4)) * Math.max(1, Math.ceil(h / 4)) * (spec.blockBytes ?? 8) * d;
  }
  parts.push(randomBytes(spec.seed, payload));
  const whole = Buffer.concat(parts);
  return spec.cut === undefined ? whole : whole.subarray(0, spec.cut);
};

/** The DDS of the world: path, spec and what the hover is expected to do (checked by the golden, not assumed). */
export const DDS_FILES: Array<{ path: string; spec: DdsSpec; note: string }> = [
  {
    path: `${TEX}wm_bc1.dds`,
    spec: { width: 1024, height: 1024, mips: 11, dxgi: 71, blockBytes: 8, seed: 11 },
    note: "BC1 1024 square",
  },
  {
    path: `${TEX}wm_bc2.dds`,
    spec: { width: 256, height: 128, mips: 9, dxgi: 74, blockBytes: 16, seed: 12 },
    note: "BC2 non-square small",
  },
  {
    path: `${TEX}wm_bc3.dds`,
    spec: { width: 1024, height: 512, mips: 11, dxgi: 77, blockBytes: 16, seed: 13 },
    note: "BC3 non-square large",
  },
  {
    path: `${TEX}wm_bc7.dds`,
    spec: { width: 600, height: 300, mips: 4, dxgi: 98, blockBytes: 16, seed: 14 },
    note: "BC7 non power of two",
  },
  {
    path: `${TEX}wm_dxt1.dds`,
    spec: { width: 128, height: 128, mips: 8, fourCc: "DXT1", blockBytes: 8, seed: 15 },
    note: "DXT1",
  },
  {
    path: `${TEX}wm_dxt3.dds`,
    spec: { width: 100, height: 60, mips: 6, fourCc: "DXT3", blockBytes: 16, seed: 16 },
    note: "DXT3 odd size",
  },
  {
    path: `${TEX}wm_dxt5.dds`,
    spec: { width: 512, height: 256, mips: 5, fourCc: "DXT5", blockBytes: 16, seed: 17 },
    note: "DXT5 512 edge",
  },
  {
    path: `${TEX}wm_bc1_cut.dds`,
    spec: { width: 1024, height: 1024, mips: 11, dxgi: 71, blockBytes: 8, seed: 18, cut: 148 + 300000 },
    note: "BC1 truncated inside mip 0: no mip present",
  },
  {
    path: `${TEX}wm_bc1_cut2.dds`,
    spec: { width: 1024, height: 1024, mips: 11, dxgi: 71, blockBytes: 8, seed: 19, cut: 148 + 524288 + 100 },
    note: "BC1 truncated inside mip 1: only mip 0 present",
  },
  {
    path: `${TEX}wm_bc4.dds`,
    spec: { width: 64, height: 64, mips: 3, dxgi: 80, blockBytes: 8, seed: 21 },
    note: "BC4 unsupported",
  },
  {
    path: `${TEX}wm_bc5.dds`,
    spec: { width: 64, height: 64, mips: 3, dxgi: 83, blockBytes: 16, seed: 22 },
    note: "BC5 unsupported",
  },
  {
    path: `${TEX}wm_bc6h.dds`,
    spec: { width: 64, height: 64, mips: 3, dxgi: 95, blockBytes: 16, seed: 23 },
    note: "BC6H unsupported",
  },
  {
    path: `${TEX}wm_dxt2.dds`,
    spec: { width: 64, height: 64, mips: 3, fourCc: "DXT2", blockBytes: 16, seed: 24 },
    note: "DXT2 unsupported",
  },
  {
    path: `${TEX}wm_dxt4.dds`,
    spec: { width: 64, height: 64, mips: 3, fourCc: "DXT4", blockBytes: 16, seed: 25 },
    note: "DXT4 unsupported",
  },
  {
    path: `${TEX}wm_rgb32.dds`,
    spec: { width: 64, height: 64, mips: 3, rgbBits: 32, seed: 26 },
    note: "uncompressed RGBA unsupported",
  },
  {
    path: `${TEX}wm_volume.dds`,
    spec: { width: 16, height: 16, mips: 3, fourCc: "DXT1", blockBytes: 8, volumeDepth: 4, seed: 27 },
    note: "3D texture unsupported",
  },
];

// ---- the world -----------------------------------------------------------------------------------------------------
export interface FilesWorld extends VisualsWorld {
  modFolder: string;
  vanillaPackNames: string[];
  /** Absolute path of every vanilla file pack and mod by name (`!!a.pack`, `variants.pack`, ...). */
  packs: Record<string, string>;
  /** What each pack holds (spelling as stored), for the model that predicts the winner of every request. */
  contents: Record<string, string[]>;
  /** Rewrites `late.pack` with the DDS it did not have (the hover-miss scenario). */
  addLateFile: () => void;
}

const nameOrder = (first: TestPackEntry, second: TestPackEntry) =>
  first.name < second.name ? -1 : first.name > second.name ? 1 : 0;

export const buildFilesWorld = async (root: string, schemaFor: SchemaFor): Promise<FilesWorld> => {
  const base = await buildVisualsWorld(root, schemaFor);
  const modFolder = path.join(root, "mods-files");
  fs.mkdirSync(modFolder, { recursive: true });
  const binding = getNativeBinding();
  if (!binding) throw new Error("the Visuals files world needs the native addon (compressed payloads)");
  const lz4 = async (plain: Buffer) => binding.compressPayload(plain, "LZ4", 3);
  const zstd = async (plain: Buffer) => binding.compressPayload(plain, "ZSTD", 3);

  const packs: Record<string, string> = {};
  const contents: Record<string, string[]> = {};
  const write = (folder: string, name: string, entries: TestPackEntry[]) => {
    const sorted = [...entries].sort(nameOrder);
    const file = path.join(folder, name);
    fs.writeFileSync(file, makePFH5Pack(sorted));
    packs[name] = file;
    contents[name] = sorted.map((entry) => entry.name);
    return file;
  };
  const e = (name: string, data: Buffer, compressed = false): TestPackEntry => ({ name, data, compressed });
  const vmd = (name: string) => `${VMD}${name}.variantmeshdefinition`;

  // ---- vanilla: data.pack
  write(base.dataFolder, "data.pack", [e(vmd("wm_all"), vmdFrom("data")), e(vmd("wm_multi"), vmdFrom("data"))]);

  // ---- vanilla: variants.pack (the unit tree, encodings, graph cases, compressed payload, animation files)
  const tree = text(
    `<VARIANT_MESH model="${MODELS}wm_unit.wsmodel">\n  <SLOT name="body">\n    <VARIANT_MESH_REFERENCE definition="${VMD}wm_child.variantmeshdefinition" />\n  </SLOT>\n</VARIANT_MESH>\n`,
  );
  write(base.dataFolder, "variants.pack", [
    e(vmd("wm_all"), vmdFrom("variants")),
    e(vmd("wm_multi"), vmdFrom("variants")),
    e(vmd("wm_vanilla_vmd"), vmdFrom("variants_vanilla")),
    e(vmd("wm_case"), vmdFrom("variants_lowercase")),
    e(vmd("wm_tree"), tree),
    e(
      vmd("wm_utf16"),
      utf16(
        `<VARIANT_MESH>\r\n<SLOT name="utf16_slot"><VARIANT_MESH model="${PARTS}utf16_é.rigid_model_v2"/></SLOT></VARIANT_MESH>`,
      ),
    ),
    e(
      vmd("wm_bom"),
      utf8Bom(
        `<VARIANT_MESH><SLOT name="bom_slot"><VARIANT_MESH model="${PARTS}bom_ü.rigid_model_v2"/></SLOT></VARIANT_MESH>`,
      ),
    ),
    e(vmd("wm_empty"), text("<VARIANT_MESH/>")),
    e(vmd("wm_zero"), Buffer.alloc(0)),
    e(
      vmd("wm_missing_ref"),
      text(
        `<VARIANT_MESH><SLOT name="gone"><VARIANT_MESH_REFERENCE definition="${VMD}wm_does_not_exist.variantmeshdefinition"/><VARIANT_MESH_REFERENCE definition=""/></SLOT></VARIANT_MESH>`,
      ),
    ),
    e(
      vmd("wm_cycle_a"),
      text(
        `<VARIANT_MESH><SLOT name="a"><VARIANT_MESH_REFERENCE definition="${VMD}wm_cycle_b.variantmeshdefinition"/></SLOT></VARIANT_MESH>`,
      ),
    ),
    e(
      vmd("wm_cycle_b"),
      text(
        `<VARIANT_MESH><SLOT name="b"><VARIANT_MESH_REFERENCE definition="${VMD}wm_cycle_a.variantmeshdefinition"/></SLOT></VARIANT_MESH>`,
      ),
    ),
    e(vmd("wm_zstd"), await zstd(vmdFrom("zstd_payload")), true),
    e(vmd("wm.dotted"), vmdFrom("dotted")),
    e(
      `${MODELS}wm_unit.wsmodel`,
      wsmodel(`${PARTS}unit.rigid_model_v2`, [`${MODELS}wm_unit.xml.material`, `${MODELS}wm_half.xml.material`]),
    ),
    e(`${PARTS}unit.rigid_model_v2`, randomBytes(31, 300)),
    e(`${PARTS}child_part.rigid_model_v2`, await zstd(randomBytes(32, 2000)), true),
    // Unit Viewer helpers: animation tables (version 4, version 2, garbage), skeletons, tech folders.
    e(
      `${BIN}wm_hu_table.bin`,
      bin(4, [
        binEntry(1, "animations/Battle/Humanoid01/Stand/wm_stand_idle_01.anim", " meta/stand.meta "),
        binEntry(33, "animations/battle/humanoid01/stand/wm_stand_idle_02.anim"),
        binEntry(32, "   "),
        binEntry(1706, "animations/battle/humanoid01/rider/wm_rider_idle.anim", "rider.meta"),
        binEntry(88, "animations/battle/humanoid01/fly/wm_fly_idle.anim"),
        binEntry(1757, "animations/battle/humanoid01/fly/wm_rfly_idle.anim"),
        binEntry(5, "animations/battle/humanoid01/walk/wm_walk.anim"),
      ]),
    ),
    e(
      `${BIN}wm_v2_table.bin`,
      bin(2, [
        binEntry(1, "animations/battle/humanoid01/stand/wm_v2_idle.anim"),
        binEntry(40, "animations/battle/x/wm_v2_idle_b.anim"),
      ]),
    ),
    e(`${BIN}wm_bad_table.bin`, randomBytes(41, 64)),
    e(`${BIN}wm_noanim_table.bin`, bin(4, [binEntry(5, "animations/battle/humanoid01/walk/wm_only_walk.anim")])),
    e(`${SKEL}wm_skel_v8.anim`, skeletonV8()),
    e(`${SKEL}wm_skel_v6.anim`, skeletonLegacy(6)),
    e(`${SKEL}wm_skel_v7.anim`, skeletonLegacy(7)),
    e(`${SKEL}wm_skel_v3.anim`, Buffer.from([...u32(3), ...u32(1)])),
    e(`${SKEL}wm_skel_cut.anim`, skeletonV8().subarray(0, 30)),
    e("variantmeshes\\wh_variantmodels\\wm\\tech\\wm_actual.anim", skeletonLegacy(6)),
    e("variantmeshes\\wh_variantmodels\\wm2\\tech\\one.anim", skeletonLegacy(6)),
    e("variantmeshes\\wh_variantmodels\\wm2\\tech\\two.anim", skeletonLegacy(7)),
    e("variantmeshes\\wh_variantmodels\\wm4\\tech\\x.anim", skeletonLegacy(6)),
    e("variantmeshes\\wh_variantmodels\\wm5\\tech\\z.anim", skeletonLegacy(6)),
  ]);

  // ---- vanilla: variants2.pack
  write(base.dataFolder, "variants2.pack", [
    e(vmd("wm_multi"), vmdFrom("variants2")),
    e(
      vmd("wm_child"),
      text(
        `<VARIANT_MESH><SLOT name="child"><VARIANT_MESH model="${PARTS}child_part.rigid_model_v2"/><VARIANT_MESH_REFERENCE definition="${VMD}wm_tree.variantmeshdefinition"/></SLOT></VARIANT_MESH>`,
      ),
    ),
    e(
      `${MODELS}wm_unit.xml.material`,
      material(`${TEX}wm_unit_base_colour.dds`, `${TEX}wm_unit_mask.dds`, `${TEX}commontextures\\wm_dither.dds`),
    ),
    e(
      `${MODELS}wm_half.xml.material`,
      material(`${TEX}wm_half_base_colour.dds`, undefined, `${TEX}wm_missing_texture.dds`),
    ),
    e(`${MODELS}wm_lz4.wsmodel`, await lz4(wsmodel(`${PARTS}lz4.rigid_model_v2`, [])), true),
    e(`${MODELS}Wm_Dup.wsmodel`, wsmodel(`${PARTS}dup_upper.rigid_model_v2`, [])),
    e(`${MODELS}wm_dup.wsmodel`, wsmodel(`${PARTS}dup_lower.rigid_model_v2`, [])),
    e("variantmeshes\\wm_unicode\\été_ünit.wsmodel", wsmodel(`${PARTS}unicode.rigid_model_v2`, [])),
    e("variantmeshes\\wm_unicode\\ÉTÉ_UPPER.wsmodel", wsmodel(`${PARTS}unicode_upper.rigid_model_v2`, [])),
    e("variantmeshes\\wm_unicode\\变体.wsmodel", wsmodel(`${PARTS}cjk.rigid_model_v2`, [])),
    e(vmd("wm_été"), vmdFrom("unicode_vmd")),
  ]);

  // ---- vanilla: variants_dds.pack
  write(base.dataFolder, "variants_dds.pack", [
    e(vmd("wm_multi"), vmdFrom("variants_dds")),
    e(`${TEX}wm_unit_base_colour.dds`, buildDds({ width: 64, height: 64, mips: 4, dxgi: 71, blockBytes: 8, seed: 51 })),
    e(`${TEX}wm_unit_mask.dds`, buildDds({ width: 64, height: 64, mips: 4, fourCc: "DXT5", blockBytes: 16, seed: 52 })),
    e(
      `${TEX}commontextures\\wm_dither.dds`,
      buildDds({ width: 32, height: 32, mips: 2, dxgi: 71, blockBytes: 8, seed: 53 }),
    ),
    e(
      `${TEX}wm_half_base_colour.dds`,
      buildDds({ width: 16, height: 16, mips: 1, fourCc: "DXT1", blockBytes: 8, seed: 54 }),
    ),
    e(`${TEX}wm_vanilla_tex.dds`, buildDds({ width: 32, height: 32, mips: 2, dxgi: 71, blockBytes: 8, seed: 55 })),
    e(
      "variantmeshes\\wm_a\\wm_collide.dds",
      buildDds({ width: 16, height: 16, mips: 1, dxgi: 71, blockBytes: 8, seed: 56 }),
    ),
    e(
      "variantmeshes\\wm_b\\WM_Collide.dds",
      buildDds({ width: 16, height: 16, mips: 1, dxgi: 71, blockBytes: 8, seed: 57 }),
    ),
    e(
      "variantmeshes\\..\\wm_escape.dds",
      buildDds({ width: 16, height: 16, mips: 1, dxgi: 71, blockBytes: 8, seed: 58 }),
    ),
    e(
      "variantmeshes\\wm_dots\\a..b.dds",
      buildDds({ width: 16, height: 16, mips: 1, dxgi: 71, blockBytes: 8, seed: 59 }),
    ),
    e(
      "variantmeshes\\wm_unicode\\Ωmega.dds",
      buildDds({ width: 16, height: 16, mips: 1, dxgi: 71, blockBytes: 8, seed: 60 }),
    ),
    e(`${TEX}wm_zero.dds`, Buffer.alloc(0)),
    e(`${TEX}wm_garbage.dds`, randomBytes(61, 200)),
    ...DDS_FILES.map((file) => e(file.path, buildDds(file.spec))),
  ]);

  // ---- mods
  write(modFolder, "!!a.pack", [
    e(vmd("wm_all"), vmdFrom("mod_aa")),
    e(vmd("wm_only_a"), vmdFrom("only_a")),
    e(vmd("wm_spell").replace("wm_spell", "WM_Spell"), vmdFrom("spell_aa")),
    e(`${TEX}wm_contested.dds`, buildDds({ width: 32, height: 32, mips: 2, dxgi: 71, blockBytes: 8, seed: 91 })),
  ]);
  const xmlEdges = (name: string, body: string) => e(vmd(name), text(body));
  write(modFolder, "!a.pack", [
    e(vmd("wm_all"), vmdFrom("mod_a")),
    e(vmd("wm_two_mods"), vmdFrom("two_a")),
    xmlEdges(
      "wm_cdata",
      `<VARIANT_MESH><SLOT name="cd"><VARIANT_MESH model="<![CDATA[${PARTS}cdata.rigid_model_v2]]>"/></SLOT><note><![CDATA[${PARTS}cdata_text.rigid_model_v2]]></note></VARIANT_MESH>`,
    ),
    xmlEdges(
      "wm_comment",
      `<!-- leading --><VARIANT_MESH><!-- inside --><SLOT name="c1"><!-- a --><VARIANT_MESH model="${PARTS}comment.rigid_model_v2"/></SLOT></VARIANT_MESH>`,
    ),
    xmlEdges(
      "wm_doctype",
      `<?xml version="1.0"?><!DOCTYPE VARIANT_MESH [<!ENTITY geo "${PARTS}entity.rigid_model_v2">]><VARIANT_MESH><SLOT name="dt"><VARIANT_MESH model="&geo;"/></SLOT></VARIANT_MESH>`,
    ),
    xmlEdges("wm_unclosed", `<VARIANT_MESH><SLOT name="open"><VARIANT_MESH model="${PARTS}unclosed.rigid_model_v2">`),
    xmlEdges(
      "wm_dupattr",
      `<VARIANT_MESH><SLOT name="first" name="second"><VARIANT_MESH model="${PARTS}dup1.rigid_model_v2" model="${PARTS}dup2.rigid_model_v2"/></SLOT></VARIANT_MESH>`,
    ),
    xmlEdges(
      "wm_two_roots",
      `<VARIANT_MESH><SLOT name="r1"><VARIANT_MESH model="${PARTS}r1.rigid_model_v2"/></SLOT></VARIANT_MESH><VARIANT_MESH><SLOT name="r2"><VARIANT_MESH model="${PARTS}r2.rigid_model_v2"/></SLOT></VARIANT_MESH>`,
    ),
    xmlEdges(
      "wm_text_frag",
      `<VARIANT_MESH><SLOT name="  padded  "><VARIANT_MESH model="  ${PARTS}trim.rigid_model_v2  "/></SLOT><a>x.dds</a><a>y.dds</a>t.dds<b/>u.dds</VARIANT_MESH>`,
    ),
    e("variantmeshes\\wh_variantmodels\\wmmod\\tech\\mod_actual.anim", skeletonLegacy(7)),
    e("variantmeshes\\wh_variantmodels\\wm5\\tech\\z.anim", skeletonLegacy(7)),
  ]);
  write(modFolder, "b.pack", [
    e(vmd("wm_all"), vmdFrom("mod_b")),
    e(vmd("wm_vanilla_vmd"), vmdFrom("b_overrides_vanilla")),
    e(vmd("wm_two_mods"), vmdFrom("two_b")),
    e(vmd("wm_case").replace("wm_case", "WM_Case"), vmdFrom("b_case")),
    e(vmd("wm_spell"), vmdFrom("spell_b")),
    e(vmd("wm_lz4_mod"), await lz4(vmdFrom("lz4_mod_payload")), true),
    e(`${TEX}wm_vanilla_tex.dds`, buildDds({ width: 32, height: 32, mips: 2, dxgi: 71, blockBytes: 8, seed: 71 })),
    e(`${TEX}wm_contested.dds`, buildDds({ width: 32, height: 32, mips: 2, dxgi: 71, blockBytes: 8, seed: 92 })),
    e("variantmeshes\\wh_variantmodels\\wm4\\tech\\y.anim", skeletonLegacy(7)),
  ]);
  // A mod pack cut inside its file index: the header promises more entries than the file holds.
  const truncatedSource = makePFH5Pack(
    [...Array.from({ length: 40 }, (_, index) => e(vmd(`wm_trunc_${index}`), vmdFrom("trunc")))].sort(nameOrder),
  );
  fs.writeFileSync(
    (packs["z_trunc.pack"] = path.join(modFolder, "z_trunc.pack")),
    truncatedSource.subarray(0, 28 + 400),
  );
  contents["z_trunc.pack"] = [];

  // `late.pack`: starts without the texture the hover-miss scenario asks for.
  const lateEntries = (withTexture: boolean): TestPackEntry[] => [
    e(vmd("wm_late"), vmdFrom("late")),
    ...(withTexture
      ? [e(`${TEX}wm_late.dds`, buildDds({ width: 64, height: 64, mips: 2, dxgi: 71, blockBytes: 8, seed: 81 }))]
      : []),
  ];
  write(modFolder, "late.pack", lateEntries(false));
  const addLateFile = () => {
    write(modFolder, "late.pack", lateEntries(true));
  };

  return { ...base, modFolder, vanillaPackNames: VANILLA_PACK_NAMES, packs, contents, addLateFile };
};

/** The `.dds` files the world has, for the hover section: every `DDS_FILES` path plus the fixed small ones. */
export const OTHER_DDS = [
  `${TEX}wm_unit_base_colour.dds`,
  `${TEX}wm_unit_mask.dds`,
  `${TEX}commontextures\\wm_dither.dds`,
  `${TEX}wm_vanilla_tex.dds`,
  `${TEX}wm_contested.dds`,
  `${TEX}wm_zero.dds`,
  `${TEX}wm_garbage.dds`,
  "variantmeshes\\wm_unicode\\Ωmega.dds",
];
