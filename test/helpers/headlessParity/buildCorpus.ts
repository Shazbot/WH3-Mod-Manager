// Builds the committed corpus of scripts/headless-parity.mjs. Everything comes from code and is
// deterministic. Run it with `node scripts/headless-parity-corpus.mjs`.
import * as fs from "node:fs";
import * as path from "node:path";
import * as zlib from "node:zlib";
import { makeRowFields } from "../../../src/automation/tables";
import { serializeDbTable, writeRawPack, type RawPackWriteEntry } from "../../../src/packCore";
import { LocVersion, type DBVersion } from "../../../src/packFileTypes";
import { buildDds, buildModel, makeWeightedFixture } from "../assetBuilders";
import { lz4CompressFrame } from "../lz4Frame";

const [, , outputArgument, projectRoot] = process.argv;
const output = path.resolve(outputArgument);

const definitions = JSON.parse(
  zlib.zstdDecompressSync(fs.readFileSync(path.join(projectRoot, "schema/schema_wh3.json.zst"))).toString("utf8"),
).definitions as Record<string, DBVersion[]>;

const definition = (table: string, version?: number): DBVersion => {
  const versions = [...definitions[`${table}_tables`]].sort((a, b) => b.version - a.version);
  const found = version === undefined ? versions[0] : versions.find((item) => item.version === version);
  if (!found) throw new Error(`No schema ${table} v${version}`);
  return found;
};

type Row = Record<string, unknown>;
/** Every field not given gets an empty value of its type (many schema fields have no usable default). */
const filled = (schema: DBVersion, row: Row): Row => {
  const result: Row = {};
  for (const field of schema.fields) {
    const type = field.field_type;
    result[field.name] =
      type === "Boolean"
        ? false
        : type === "OptionalStringU8"
          ? null
          : type === "I64"
            ? "0"
            : type.startsWith("String")
              ? ""
              : 0;
  }
  return { ...result, ...row };
};
/** A DB table of the bundled WH3 schema; `marker: false` writes it without a version marker. */
const db = (table: string, rows: Row[], options: { file?: string; version?: number; marker?: boolean } = {}) => {
  const schema = definition(table, options.version);
  return {
    name: `db\\${table}_tables\\${options.file ?? "data"}`,
    buffer: serializeDbTable(
      schema,
      rows.map((row) => makeRowFields(schema, filled(schema, row), false)),
      options.marker === false ? {} : { version: schema.version },
    ),
  };
};

const loc = (entries: Record<string, string>, name = "text\\db\\names.loc") => ({
  name,
  buffer: serializeDbTable(
    LocVersion,
    Object.entries(entries).map(([key, text]) => makeRowFields(LocVersion, { key, text, tooltip: false }, false)),
    { preamble: Buffer.from([255, 254, 76, 79, 67, 0, 1, 0, 0, 0]) },
  ),
});

const text = (name: string, content: string) => ({ name, buffer: Buffer.from(content, "utf8") });
const bytes = (name: string, buffer: Buffer) => ({ name, buffer });

const write = async (
  relativePath: string,
  entries: RawPackWriteEntry[],
  options: { byteMask?: number; dependencies?: string[]; trailingBytes?: Buffer } = {},
) => {
  const target = path.join(output, relativePath);
  fs.mkdirSync(path.dirname(target), { recursive: true });
  await writeRawPack(target, entries, {
    game: "wh3",
    byteMask: options.byteMask ?? 3,
    refFileCount: 0,
    headerBuffer: Buffer.from([0xff, 0xff, 0xff, 0x7f]),
    dependencies: options.dependencies ?? [],
    ...(options.trailingBytes ? { trailingBytes: options.trailingBytes } : {}),
  });
};

const file = (relativePath: string, content: string | Buffer) => {
  const target = path.join(output, relativePath);
  fs.mkdirSync(path.dirname(target), { recursive: true });
  fs.writeFileSync(target, content);
};

// ---- DDS ------------------------------------------------------------------------------------

/** A DX10 (or legacy FourCC) texture whose mips have the exact size for `blockBytes`/`pixelBytes`. */
const dx10 = (
  width: number,
  height: number,
  mips: number,
  dxgi: number,
  unit: { blockBytes?: number; pixelBytes?: number },
  surfaces = 1,
  seed = 0,
) => {
  const header = Buffer.alloc(148);
  header.write("DDS ");
  header.writeUInt32LE(124, 4);
  header.writeUInt32LE(0x21007, 8);
  header.writeUInt32LE(height, 12);
  header.writeUInt32LE(width, 16);
  header.writeUInt32LE(mips, 28);
  header.writeUInt32LE(32, 76);
  header.writeUInt32LE(4, 80);
  header.write("DX10", 84);
  header.writeUInt32LE(dxgi, 128);
  header.writeUInt32LE(3, 132);
  header.writeUInt32LE(surfaces, 140);
  const chunks = [header];
  for (let surface = 0; surface < surfaces; surface++)
    for (let level = 0; level < mips; level++) {
      const w = Math.max(1, width >> level);
      const h = Math.max(1, height >> level);
      const size = unit.blockBytes ? Math.ceil(w / 4) * Math.ceil(h / 4) * unit.blockBytes : w * h * unit.pixelBytes!;
      const chunk = Buffer.alloc(size);
      for (let index = 0; index < size; index++) chunk[index] = (index * 7 + level * 13 + surface * 29 + seed) & 255;
      chunks.push(chunk);
    }
  return Buffer.concat(chunks);
};

// ---- the unit world -------------------------------------------------------------------------

const VMD = "variantmeshes\\variantmeshdefinitions";
const MODELS = "variantmeshes\\wh_variantmodels\\hu1\\emp";
const TEXTURES = "variantmeshes\\_textures";

const wsmodel = (geometry: string, material: string, parts = 1) =>
  `<model version="1"><geometry>${geometry}</geometry><materials>${Array.from(
    { length: parts },
    (_, index) => `<material lod_index="0" part_index="${index}">${material}</material>`,
  ).join("")}</materials></model>`;

const material = (name: string, textures: Array<[string, string]>) =>
  `<material><name>${name}</name><shader>shaders\\weighted.xml.shader</shader><textures>${textures
    .map(([slot, source]) => `<texture><slot>${slot}</slot><source>${source}</source></texture>`)
    .join(
      "",
    )}</textures><params><param><name>roughness</name><type>float</type><value>0.5</value></param></params></material>`;

const vmd = (model: string, extra = "") =>
  `<VARIANT_MESH><SLOT name="body"><VARIANT_MESH model="${model}" skeleton="skeletons\\humanoid01.anim"/></SLOT>${extra}</VARIANT_MESH>`;

const bodyModel = (diffuse: string, options: { shift?: number; alpha?: number } = {}) =>
  buildModel({
    lods: [
      [
        {
          name: "body",
          positionShift: options.shift ?? 0,
          alpha: options.alpha ?? 0,
          textures: [
            [0, diffuse],
            [11, `${TEXTURES}\\spec.dds`],
            [12, `${TEXTURES}\\gloss.dds`],
          ],
        },
        { name: "head", materialType: 70, textures: [[27, `${TEXTURES}\\base_colour.dds`]] },
      ],
      [{ name: "body_lod1", textures: [[0, diffuse]] }],
    ],
  });

const unitTables = (suffix: { numMen?: number; diffuseVariant?: string } = {}) => [
  db("main_units", [
    {
      unit: "emp_swords",
      land_unit: "emp_swords_land",
      caste: "melee_infantry",
      num_men: suffix.numMen ?? 120,
      ui_unit_group_land: "inf_group",
      unique_index: "9223372036854775807",
      melee_cp: 1.25,
    },
    {
      unit: "emp_cavalry",
      land_unit: "emp_cavalry_land",
      caste: "melee_cavalry",
      num_men: 60,
      ui_unit_group_land: "cav_group",
    },
    {
      unit: "emp_cannon",
      land_unit: "emp_cannon_land",
      caste: "warmachine",
      num_men: 24,
      ui_unit_group_land: "inf_group",
    },
    { unit: "emp_lord", land_unit: "emp_lord_land", caste: "lord", num_men: 1, ui_unit_group_land: "inf_group" },
  ]),
  db("land_units", [
    { key: "emp_swords_land", category: "inf_melee", class: "inf", num_mounts: 0, num_engines: 0 },
    { key: "emp_cavalry_land", category: "cavalry", class: "cav", mount: "horse", num_mounts: 60 },
    { key: "emp_cannon_land", category: "war_machine", class: "art", engine: "cannon", num_engines: 4 },
    { key: "emp_lord_land", category: "inf_melee", class: "com" },
  ]),
  db("ui_unit_groupings", [
    { key: "inf_group", parent_group: "infantry" },
    { key: "cav_group", parent_group: "cavalry" },
  ]),
  db("ui_unit_group_parents", [{ key: "infantry" }, { key: "cavalry" }]),
  db("unit_variants", [
    { unit: "emp_swords_land", faction: "emp_reikland", variant: "emp_swords_var", name: "swords_reik" },
    { unit: "emp_swords_land", faction: "emp_middenland", variant: "emp_swords_alt", name: "swords_midd" },
    { unit: "emp_cavalry_land", faction: "emp_reikland", variant: "emp_cav_var", name: "cav_reik" },
    { unit: "emp_cannon_land", faction: "emp_reikland", variant: "emp_crew_var", name: "crew_reik" },
  ]),
  db("variants", [
    { variant_name: "emp_swords_var", variant_filename: suffix.diffuseVariant ?? "emp_sword" },
    { variant_name: "emp_swords_alt", variant_filename: "emp_sword_alt" },
    { variant_name: "emp_cav_var", variant_filename: "emp_rider" },
    { variant_name: "emp_crew_var", variant_filename: "emp_crew" },
    { variant_name: "horse_var", variant_filename: "horse" },
    { variant_name: "cannon_var", variant_filename: "cannon" },
    { variant_name: "lord_var", variant_filename: "emp_lord" },
  ]),
  db("factions", [
    { key: "emp_reikland", subculture: "emp_sc", index: "1" },
    { key: "emp_middenland", subculture: "emp_sc", index: "2" },
  ]),
  db("cultures_subcultures", [{ subculture: "emp_sc", culture: "emp_culture" }]),
  db("units_custom_battle_permissions", [
    { unit: "emp_swords", faction: "emp_reikland", general_unit: false },
    { unit: "emp_cavalry", faction: "emp_reikland", general_unit: false },
    { unit: "emp_lord", faction: "emp_reikland", general_unit: true, general_uniform: "lord_uniform" },
  ]),
  db("units_to_exclusive_faction_permissions", [{ key: "emp_cavalry", faction: "emp_middenland", allowed: true }]),
  db("building_units_allowed", [
    { key: 1, unit: "emp_swords", building: "barracks_1", conditions: 0, enabled: true },
    { key: 2, unit: "emp_cannon", building: "forge_2", faction: "emp_reikland", conditions: 0, enabled: true },
  ]),
  db("building_culture_variants", [
    { building: "barracks_1", culture: "emp_culture" },
    { building: "forge_2", culture: "emp_culture" },
  ]),
  db("mercenary_unit_groups", [{ key: "emp_ror", unit_record: "emp_swords", max_count: 1 }]),
  db("unit_set_to_unit_junctions", [{ unit_set: "emp_infantry", unit_record: "emp_swords" }]),
  db("mounts", [{ key: "horse", variant: "horse_var" }]),
  db("battlefield_engines", [{ key: "cannon", variant: "cannon_var", model: "cannon_model" }]),
  db("land_units_to_extra_engines", [{ land_unit: "emp_cannon_land", battle_engine: "cannon" }]),
  db("agent_subtypes", [{ key: "emp_general", associated_unit_override: "emp_lord" }]),
  db("faction_agent_permitted_subtypes", [{ faction: "emp_reikland", agent: "general", subtype: "emp_general" }]),
  db("campaign_character_art_sets", [{ art_set_id: "emp_art", agent_subtype: "emp_general", faction: "emp_reikland" }]),
  db("campaign_character_arts", [{ id: "1", art_set_id: "emp_art", uniform: "lord_uniform" }]),
  db("agent_uniforms", [{ uniform_name: "lord_uniform", battle_filename: "lord_var", filename: "lord_var" }]),
];

const unitAssets = (diffuse = `${TEXTURES}\\diffuse.dds`) => [
  text(
    `${VMD}\\emp_sword.variantmeshdefinition`,
    vmd(
      `${MODELS}\\body.wsmodel`,
      `<SLOT name="weapon"><VARIANT_MESH_REFERENCE definition="${VMD}\\sword.variantmeshdefinition"/></SLOT>`,
    ),
  ),
  text(`${VMD}\\sword.variantmeshdefinition`, vmd(`${MODELS}\\weapon.rigid_model_v2`)),
  text(`${VMD}\\emp_sword_alt.variantmeshdefinition`, vmd(`${MODELS}\\body.rigid_model_v2`)),
  text(`${VMD}\\emp_rider.variantmeshdefinition`, vmd(`${MODELS}\\body.wsmodel`)),
  text(`${VMD}\\emp_crew.variantmeshdefinition`, vmd(`${MODELS}\\body.wsmodel`)),
  text(`${VMD}\\horse.variantmeshdefinition`, vmd(`${MODELS}\\horse.rigid_model_v2`)),
  text(`${VMD}\\cannon.variantmeshdefinition`, vmd(`${MODELS}\\cannon.rigid_model_v2`)),
  text(`${VMD}\\emp_lord.variantmeshdefinition`, vmd(`${MODELS}\\body.wsmodel`)),
  text(`${MODELS}\\body.wsmodel`, wsmodel(`${MODELS}\\body.rigid_model_v2`, `${MODELS}\\body.xml.material`, 2)),
  text(
    `${MODELS}\\body.xml.material`,
    material("weighted_alpha_on", [
      ["t_xml_base_colour", `${TEXTURES}\\base_colour.dds`],
      ["t_xml_normal", `${TEXTURES}\\normal.dds`],
      ["t_xml_dither", `${TEXTURES}\\dither.dds`],
    ]),
  ),
  bytes(`${MODELS}\\body.rigid_model_v2`, bodyModel(diffuse)),
  bytes(`${MODELS}\\weapon.rigid_model_v2`, bodyModel(diffuse)),
  bytes(`${MODELS}\\horse.rigid_model_v2`, makeWeightedFixture({ version: 7, textures: [[0, diffuse]] })),
  bytes(`${MODELS}\\cannon.rigid_model_v2`, makeWeightedFixture({ version: 6, textures: [[0, diffuse]] })),
];

const textures = (seed = 0) => [
  bytes(`${TEXTURES}\\diffuse.dds`, buildDds(16, 16, 5)),
  bytes(`${TEXTURES}\\spec.dds`, dx10(16, 8, 4, 77, { blockBytes: 16 }, 1, seed)),
  bytes(`${TEXTURES}\\gloss.dds`, dx10(8, 8, 1, 80, { blockBytes: 8 })),
  bytes(`${TEXTURES}\\base_colour.dds`, dx10(32, 32, 6, 98, { blockBytes: 16 }, 1, seed)),
  bytes(`${TEXTURES}\\normal.dds`, dx10(8, 8, 4, 83, { blockBytes: 16 })),
  bytes(`${TEXTURES}\\mask.dds`, dx10(4, 4, 3, 28, { pixelBytes: 4 }, 1, seed)),
];

const unitLoc = (swordsName = "Schwertkämpfer des Reiches") => ({
  land_units_onscreen_name_emp_swords_land: swordsName,
  land_units_onscreen_name_emp_cavalry_land: "Reiksguard Ritter",
  land_units_onscreen_name_emp_cannon_land: "大砲",
  land_units_onscreen_name_emp_lord_land: "{{tr:lord_title}}",
  ui_text_replacements_localised_text_lord_title: "Жёлтый Капитан",
  factions_screen_name_emp_reikland: "Reikland",
  cultures_subcultures_name_emp_sc: "Empire",
});

// ---- packs ----------------------------------------------------------------------------------

const script = `-- headless parity\nlocal name = "Grüße 皇"\nfunction emp_swords()\n  return "emp_swords", name\nend\nout("FindMe findme")\n`;

// The writer has no OptionalI32 encoder; its stored form is a presence byte followed by an I32.
const optionalI32Table = () => {
  const real = definition("start_pos_characters");
  const stored: DBVersion = {
    ...real,
    fields: real.fields.flatMap((field) =>
      (field.field_type as string) === "OptionalI32"
        ? [
            { ...field, name: `${field.name}_present`, field_type: "Boolean" as const },
            { ...field, field_type: "I32" as const },
          ]
        : [field],
    ),
  };
  const rows: Row[] = [
    {
      ID: "1",
      Name: "Karl",
      faction: "emp_reikland",
      turns_died_before_start_present: true,
      turns_died_before_start: 3,
    },
    { ID: "2", Name: "Balthasar", faction: "emp_reikland" },
  ];
  return {
    name: "db\\start_pos_characters_tables\\data",
    buffer: serializeDbTable(
      stored,
      rows.map((row) => makeRowFields(stored, filled(stored, row), false)),
      { version: real.version },
    ),
  };
};

const manyFieldTables = () => [
  db("_kv_rules", [
    { key: "probe", value: 84 },
    { key: "Ünicode_キー", value: -0.5 },
    { key: "third", value: 0.1 },
  ]),
  db("_kv_rules", [{ key: "unmarked", value: 1.5 }], { file: "unmarked", marker: false }),
  db("advisors", [{ advisor_name: "karl", advisor_icon_path: "ui\\portraits\\Kärl 皇.png" }]),
  db("ui_main_theme_options", [
    { main_theme: "empire", main_theme_colour: 16711680, fullscreen_background_colour: 255 },
  ]),
  optionalI32Table(),
  db("start_pos_regions", [{ id: "1", region: "reikland", campaign: "main", capture_prestige: -7 }]),
  db("audio_ui_cooldowns", [{ cooldown_time: 0.25, event: "click", cooldown_event: "click_cd" }]),
  // An older schema version of a table that also exists in its newest version.
  db("main_units", [{ unit: "old_unit", land_unit: "emp_swords_land", num_men: 10 }], { file: "old", version: 7 }),
];

const baseEntries = (): RawPackWriteEntry[] => [
  ...manyFieldTables(),
  ...unitTables(),
  loc(unitLoc()),
  ...unitAssets(),
  ...textures(),
  text("script\\campaign\\mod\\parity.lua", script),
  text("script\\other\\parity.lua", "-- second file of the same name\n"),
  text("ui\\frontend ui\\layout.xml", '<layout><component id="FindMe"/></layout>'),
  text("text\\notes.txt", "abcdefghij\n".repeat(20)),
  bytes("ui\\icon.png", Buffer.from([0x89, 0x50, 0x4e, 0x47, 13, 10, 26, 10, 1, 2, 3])),
  bytes("data\\opaque.bin", Buffer.from(Array.from({ length: 64 }, (_, index) => index))),
];

const modEntries = (): RawPackWriteEntry[] => [
  db("_kv_rules", [{ key: "probe", value: 99 }], { file: "zz_mod" }),
  db("main_units", [{ unit: "emp_swords", land_unit: "emp_swords_land", caste: "melee_infantry", num_men: 160 }], {
    file: "zz_mod",
  }),
  loc({ land_units_onscreen_name_emp_swords_land: "Épées de l'Empire" }, "text\\db\\zz_mod.loc"),
  bytes(`${TEXTURES}\\diffuse.dds`, buildDds(16, 16, 5, undefined, 1)),
];

/** `base.pack` with one change of every kind pack_diff reports. */
const afterEntries = (): RawPackWriteEntry[] => {
  const entries = baseEntries().filter((entry) => entry.name !== "data\\opaque.bin");
  const replace = (next: RawPackWriteEntry) => {
    const index = entries.findIndex((entry) => entry.name === next.name);
    if (index < 0) entries.push(next);
    else entries[index] = next;
  };
  replace(
    db("_kv_rules", [
      { key: "probe", value: 85 },
      { key: "added", value: 1 },
    ]),
  );
  for (const table of unitTables({ numMen: 140, diffuseVariant: "emp_sword_alt" })) replace(table);
  replace(loc(unitLoc("Greatswords")));
  replace(bytes(`${MODELS}\\body.rigid_model_v2`, bodyModel(`${TEXTURES}\\diffuse2.dds`, { shift: 2, alpha: 1 })));
  replace(text(`${VMD}\\emp_rider.variantmeshdefinition`, vmd(`${MODELS}\\weapon.rigid_model_v2`)));
  replace(bytes(`${TEXTURES}\\spec.dds`, dx10(16, 8, 4, 77, { blockBytes: 16 }, 1, 3)));
  replace(bytes(`${TEXTURES}\\diffuse.dds`, buildDds(16, 16, 4)));
  replace(text("script\\campaign\\mod\\parity.lua", `${script}-- changed\n`));
  replace(bytes("data\\moved.bin", Buffer.from(Array.from({ length: 64 }, (_, index) => index))));
  return entries;
};

const sized = (size: number, frame: Buffer) => {
  const prefix = Buffer.alloc(4);
  prefix.writeUInt32LE(size);
  return Buffer.concat([prefix, frame]);
};

const compressedEntries = async (): Promise<RawPackWriteEntry[]> => {
  const plain = Buffer.from("compressed payload line Grüße\n".repeat(64), "utf8");
  const entry = (name: string, raw: Buffer, frame: Buffer) => ({
    name,
    buffer: sized(raw.length, frame),
    is_compressed: true,
  });
  const table = db("_kv_rules", [{ key: "packed", value: 2 }]);
  const locFile = loc({ packed_key: "Grüße 皇" }, "text\\db\\packed.loc");
  return [
    entry("text\\zstd.txt", plain, zlib.zstdCompressSync(plain)),
    entry("text\\lz4.txt", plain, await lz4CompressFrame(plain)),
    entry("text\\zlib.txt", plain, zlib.deflateSync(plain)),
    entry("text\\deflate.txt", plain, zlib.deflateRawSync(plain)),
    entry(table.name, table.buffer, zlib.zstdCompressSync(table.buffer)),
    entry(locFile.name, locFile.buffer, await lz4CompressFrame(locFile.buffer)),
    entry(`${TEXTURES}\\packed.dds`, buildDds(8, 8, 4), zlib.zstdCompressSync(buildDds(8, 8, 4))),
    entry(
      `${MODELS}\\packed.rigid_model_v2`,
      makeWeightedFixture({ version: 8 }),
      zlib.zstdCompressSync(makeWeightedFixture({ version: 8 })),
    ),
  ];
};

/** A version 7 model with one custom_terrain part: a 256-byte texture path and a single 36-byte vertex. */
const terrainModel = () => {
  const mesh = 168;
  const vertexOffset = 80 + 256;
  const indexOffset = vertexOffset + 36;
  const out = Buffer.alloc(mesh + indexOffset + 6);
  out.write("RMV2", 0, "ascii");
  out.writeUInt32LE(7, 4);
  out.writeUInt32LE(1, 8);
  [1, 36, 6, mesh].forEach((value, i) => out.writeUInt32LE(value, 140 + i * 4));
  out.writeFloatLE(25, 156);
  out.writeUInt16LE(49, mesh);
  [indexOffset + 6, vertexOffset, 1, indexOffset, 3].forEach((value, i) => out.writeUInt32LE(value, mesh + 4 + i * 4));
  out.write("textures\\terrain.dds", mesh + 80, "utf8");
  return out;
};

const rigidEntries = (): RawPackWriteEntry[] => {
  const all: RawPackWriteEntry[] = [];
  const add = (name: string, buffer: Buffer) => all.push(bytes(`models\\${name}.rigid_model_v2`, buffer));
  for (const version of [6, 7, 8] as const) add(`v${version}_weighted`, makeWeightedFixture({ version }));
  for (const format of [0, 1, 4, 5, 6, 13])
    add(`format${format}`, makeWeightedFixture({ version: 8, format, materialType: format === 1 ? 65 : 70 }));
  add("v6_cinematic", makeWeightedFixture({ version: 6, format: 4 }));
  add("unsupported_material", makeWeightedFixture({ materialType: 68, unsupportedMaterial: 3 }));
  add("unknown_material", makeWeightedFixture({ materialType: 22 }));
  add("custom_terrain", terrainModel());
  add("custom_terrain_bad_stride", makeWeightedFixture({ materialType: 49 }));
  add("alpha_duplicate", buildModel({ lods: [[{ alphaDuplicates: [0, 1] }]] }));
  add("alpha_missing", buildModel({ lods: [[{ alpha: null }]] }));
  add("patchable", bodyModel(`${TEXTURES}\\diffuse.dds`));
  add("bad_index", makeWeightedFixture({ invalidIndex: true }));
  add("non_finite", makeWeightedFixture({ nonFiniteUv: true }));
  add("truncated", makeWeightedFixture().subarray(0, 200));
  const version5 = makeWeightedFixture();
  version5.writeUInt32LE(5, 4);
  add("version5", version5);
  return all;
};

const brokenPayloads = (): RawPackWriteEntry[] => {
  const table = db("_kv_rules", [{ key: "probe", value: 1 }]);
  const unknownVersion = Buffer.from(table.buffer);
  unknownVersion.writeInt32LE(4242, 4);
  return [
    { name: "text\\garbage_compressed.txt", buffer: Buffer.from([9, 0, 0, 0, 1, 2, 3, 4, 5]), is_compressed: true },
    text("ui\\broken.xml", "<layout><component></layout>"),
    text(`${VMD}\\broken.variantmeshdefinition`, "<VARIANT_MESH>"),
    text("models\\broken.wsmodel", "<model><geometry>"),
    bytes("models\\broken.rigid_model_v2", Buffer.from("RMV2 but not really")),
    bytes("db\\_kv_rules_tables\\future", unknownVersion),
    bytes("db\\not_a_real_table_tables\\data", table.buffer),
    bytes("db\\_kv_rules_tables\\truncated", table.buffer.subarray(0, table.buffer.length - 3)),
    bytes("text\\db\\broken.loc", Buffer.from("not a loc file")),
    text("..\\escape.txt", "outside"),
    text("dup.txt", "first"),
    text("DUP.txt", "second"),
    text("script\\plain.lua", "return 1\n"),
  ];
};

const main = async () => {
  fs.rmSync(output, { recursive: true, force: true });
  fs.mkdirSync(output, { recursive: true });

  await write("base.pack", baseEntries(), { dependencies: ["dep_a.pack", "dep_b.pack"] });
  await write("mod.pack", modEntries(), { dependencies: ["base.pack"] });
  await write("after.pack", afterEntries(), { dependencies: ["dep_a.pack"] });
  await write("compressed.pack", await compressedEntries());
  await write("rigid.pack", rigidEntries());
  await write("movie.pack", [text("movies\\intro.txt", "movie")], { byteMask: 4 });
  await write("empty.pack", []);
  await write("trailing.pack", [text("text\\a.txt", "a")], { trailingBytes: Buffer.from([0xde, 0xad, 0xbe, 0xef]) });
  await write(
    "hashed.pack",
    [
      { name: "text\\one.txt", buffer: Buffer.from("one"), file_name_hash: 0x11223344 },
      { name: "text\\two.txt", buffer: Buffer.from("two"), file_name_hash: 0x55667788 },
    ],
    { byteMask: 0x43 },
  );
  await write("space name ü.pack", [text("text\\ü folder\\皇.txt", "unicode path")]);

  await write("broken/payloads.pack", brokenPayloads());
  // Damaged payloads without an unsafe path, so whole-pack operations can continue past them.
  await write(
    "broken/unreadable.pack",
    brokenPayloads().filter((entry) => !["..\\escape.txt", "dup.txt", "DUP.txt"].includes(entry.name)),
  );
  await write("broken/duplicate.pack", [
    text("a.txt", "1"),
    text("A.txt", "2"),
    db("_kv_rules", []),
    db("_kv_rules", []),
  ]);
  const whole = fs.readFileSync(path.join(output, "base.pack"));
  file("broken/truncated_header.pack", whole.subarray(0, 20));
  file("broken/truncated_data.pack", whole.subarray(0, whole.length - 100));
  file("broken/bad_magic.pack", Buffer.concat([Buffer.from("XXXX"), whole.subarray(4, 200)]));
  const lying = Buffer.from(whole.subarray(0, 200));
  lying.writeInt32LE(100000, 16);
  file("broken/bad_index.pack", lying);

  // A fake installation: <library>/steamapps/common/<game>/data and the workshop content folder.
  const data = "game/steamapps/common/Total War WARHAMMER III/data";
  const workshop = "game/steamapps/workshop/content/1142710";
  await write(`${data}/vanilla_db.pack`, [...unitTables(), ...manyFieldTables().slice(0, 1)]);
  await write(`${data}/vanilla_assets.pack`, [...unitAssets(), ...textures()]);
  await write(`${data}/local_en.pack`, [loc(unitLoc())]);
  await write(`${data}/local_fr.pack`, [loc({ land_units_onscreen_name_emp_swords_land: "Épéistes" })]);
  await write(`${data}/in_data_mod.pack`, [text("script\\in_data.lua", "return 'data'\n")]);
  file(
    `${data}/manifest.txt`,
    "vanilla_db.pack\t1\nvanilla_assets.pack\t2\nlocal_en.pack\t3\nlocal_fr.pack\t4\ntext/build_info\n",
  );
  file(`${data}/text/build_info`, "build 1\n");
  await write(`${workshop}/111/workshop_mod.pack`, [text("script\\workshop.lua", "return 'workshop'\n")]);
  await write(`${workshop}/222/shared_name.pack`, [text("a.txt", "222")]);
  await write(`${workshop}/333/shared_name.pack`, [text("a.txt", "333")]);
  file("emptydata/manifest.txt", "\n");
  file("nomanifest/readme.txt", "no manifest here\n");
  file("escapedata/manifest.txt", "..\\outside.pack\t1\n");

  // Loose files used by pack_create and pack_write_files.
  file("loose/setup.lua", "return 'setup'\n");
  file("loose/blob.bin", Buffer.from([0, 1, 2, 3, 255]));
  file("loose/not_json.json", "{ nope");
  file("loose/array.json", "[1]");
};

void main();
