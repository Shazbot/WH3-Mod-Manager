/**
 * Deterministic inputs for the unit painter pack goldens (S16-0). Nothing here is random and nothing is checked in as
 * a binary: every byte comes from `(i * 31 + seed) & 0xff` (host output) or a tiny counter (tiles). The same inputs feed
 * the TypeScript goldens today and the Rust port later.
 */
export const GOLDEN_ASSET = "variantmeshes\\variantmeshdefinitions\\wh_variantmodels\\hu1\\emp\\emp_ch_karl.variantmeshdefinition";
export const GOLDEN_BODY_TEXTURE = "variantmeshes\\wh_variantmodels\\hu1\\emp\\emp_karl_franz\\tex\\emp_karl_franz_body_01_base_colour.dds";
export const GOLDEN_DECAL_TARGET = "variantmeshes\\wh_variantmodels\\hu1\\emp\\emp_karl_franz\\tex\\emp_karl_franz_armour_01_base_colour.dds";
export const GOLDEN_DECAL_NORMAL = "variantmeshes\\wh_variantmodels\\hu1\\emp\\emp_karl_franz\\tex\\emp_karl_franz_armour_01_normal.dds";

export const seededBytes = (seed: number, size: number) => {
  const bytes = new Uint8Array(size);
  for (let i = 0; i < size; i += 1) bytes[i] = (i * 31 + seed) & 0xff;
  return bytes;
};

/** A 64x64 RGBA tile whose bytes are `(i + key) & 0xff`. */
export const goldenTileBytes = (key: number) => {
  const bytes = new Uint8Array(64 * 64 * 4);
  for (let i = 0; i < bytes.length; i += 1) bytes[i] = (i + key) & 0xff;
  return bytes;
};

/** A 64x64 bit mask tile (512 bytes, 1 bit per pixel) whose bytes are `(i * 7 + key) & 0xff`. */
export const goldenMaskBytes = (key: number) => {
  const bytes = new Uint8Array((64 * 64) / 8);
  for (let i = 0; i < bytes.length; i += 1) bytes[i] = (i * 7 + key) & 0xff;
  return bytes;
};

/** What the fake host writes into its `generated` folder: sizes 1, 100 and 4096, one manifest that must be skipped. */
export const goldenHostFiles = [
  { path: GOLDEN_ASSET, seed: 1, size: 100 },
  { path: "variantmeshes\\whmm_unit_painter\\emp_painted\\models\\001_torso.wsmodel", seed: 2, size: 1 },
  { path: "variantmeshes\\whmm_unit_painter\\emp_painted\\materials\\torso.xml.material", seed: 3, size: 4096 },
  { path: "variantmeshes\\whmm_unit_painter\\emp_painted\\textures\\torso_base_colour.dds", seed: 4, size: 100 },
  { path: "variantmeshes\\whmm_unit_painter\\emp_painted\\textures\\torso_normal.dds", seed: 5, size: 4096 },
  { path: "whmm_unit_painter_manifest_x.json", seed: 6, size: 100 },
];

/**
 * "caseOnly": slot paths that differ only by case, which the writer sorts with localeCompare and the reader then refuses
 * ("The unit painter project repeats slot ..."), so those packs cannot be reopened today (a TypeScript quirk the goldens
 * pin). "distinct": mixed-case slot paths that stay distinct case-insensitively and reopen fine.
 */
export type GoldenSlots = "caseOnly" | "caseOnlyDeduped" | "distinct";

export const goldenVariantSelections = (slots: GoldenSlots) =>
  slots === "caseOnlyDeduped"
    ? // What the Rust painter export sends to the writer for the "caseOnly" list: case-insensitive dedupe, last spelling and
      // choice win at the first entry's position. The TypeScript writer turns this into the Rust-only goldens.
      [
        { slotPath: "head/hair", choiceIndex: 2 },
        { slotPath: "body/Armour", choiceIndex: 3 },
      ]
    : slots === "caseOnly"
    ? [
        { slotPath: "head/Hair", choiceIndex: 1 },
        { slotPath: "head/hair", choiceIndex: 2 },
        { slotPath: "Body/armour", choiceIndex: 0 },
        { slotPath: "body/Armour", choiceIndex: 3 },
      ]
    : [
        { slotPath: "head/Hair", choiceIndex: 1 },
        { slotPath: "body/armour", choiceIndex: 0 },
        { slotPath: "Cloak/_trim", choiceIndex: 4 },
        { slotPath: "cloak/trim", choiceIndex: 2 },
      ];

export const goldenFactionScope = () => ({
  faction: "wh_main_emp_empire",
  unitKey: "wh_main_emp_cha_karl_franz",
  sourceVariantName: "emp_karl_franz_01",
  unitVariantName: "Karl Franz (painted)",
  unitCard: "wh_main_emp_cha_karl_franz",
  sourceVariantDetails: {
    techFolder: "emp_karl",
    variantFilename: "emp_ch_karl",
    lowPolyFilename: "emp_ch_karl_low",
    // JS Number() accepts these; the schema default is used for the empty one.
    mountScale: "0x10",
    scale: "1e0",
    scaleVariation: "",
    superLowPolyFilename: "",
  },
  newVariantName: "emp_karl_franz_painted",
  newVariantFilename: "emp_ch_karl_painted",
});

/** A 2-layer project: a paint layer (tiles 0, 2, 5 given out of order) and a decal layer with a 2-tile mask. */
export const goldenProjectState = (options: { factionScope: boolean }) => ({
  activeLayerId: "decal_1",
  usedColorHistory: ["#FF0000", "#00ff00", "#ff0000"],
  selectedColor: "#AABBCC",
  ...(options.factionScope ? { factionScope: goldenFactionScope() } : {}),
  layers: [
    {
      id: "paint_1",
      name: " Base Paint ",
      visible: true,
      opacity: 1,
      textures: [
        {
          sourceVirtualPath: GOLDEN_BODY_TEXTURE,
          width: 192,
          height: 128,
          tiles: [5, 0, 2].map((key) => ({ key, rgbaBytes: goldenTileBytes(key) })),
        },
      ],
    },
    {
      id: "decal_1",
      name: "Décal",
      visible: false,
      opacity: 0.5,
      kind: "decal",
      textures: [],
      decal: {
        targetSourceVirtualPath: GOLDEN_DECAL_TARGET,
        normalSourceVirtualPath: GOLDEN_DECAL_NORMAL,
        sourceName: "badge.png",
        sourceWidth: 8,
        sourceHeight: 8,
        sourceRgbaBytes: seededBytes(9, 8 * 8 * 4),
        centerU: 0.25,
        centerV: 0.75,
        widthU: 0.1,
        heightV: 0.2,
        rotationDeg: 12.5,
        tintEnabled: true,
        tint: { r: 12.4, g: 200.5, b: 255 },
        affectNormal: true,
        normalStrength: 0.75,
        normalHeightSource: "alpha",
        flipX: true,
        flipY: false,
        placementMask: {
          width: 128,
          height: 128,
          tiles: [3, 1].map((key) => ({ key, maskBytes: goldenMaskBytes(key) })),
        },
      },
    },
  ],
});

/** The RGBA the renderer sends to the host for the painted body texture (the fake host ignores the content). */
export const goldenTextures = () => [
  {
    fileName: "body.rgba",
    sourceVirtualPath: GOLDEN_BODY_TEXTURE,
    width: 2,
    height: 2,
    rgbaBytes: seededBytes(7, 2 * 2 * 4),
  },
];

export interface GoldenCase {
  name: string;
  /** Faction scope in the project (needs the bundled WH3 schema). */
  factionScope: boolean;
  /** No painted textures: project-only pack, no host. */
  projectOnly: boolean;
  slots: GoldenSlots;
}

export const GOLDEN_CASES: GoldenCase[] = [
  { name: "withoutFactionScope", factionScope: false, projectOnly: false, slots: "caseOnly" },
  { name: "withFactionScope", factionScope: true, projectOnly: false, slots: "caseOnly" },
  { name: "projectOnly", factionScope: false, projectOnly: true, slots: "caseOnly" },
  { name: "distinctSlotsWithoutFactionScope", factionScope: false, projectOnly: false, slots: "distinct" },
  { name: "distinctSlotsWithFactionScope", factionScope: true, projectOnly: false, slots: "distinct" },
  { name: "distinctSlotsProjectOnly", factionScope: true, projectOnly: true, slots: "distinct" },
];

/** Rust-only goldens (`rustCaseOnlyDeduped` in the fixture): the "caseOnly" cases with the deduped selection list. */
export const DEDUPED_GOLDEN_CASES: GoldenCase[] = GOLDEN_CASES.filter((entry) => entry.slots === "caseOnly").map((entry) => ({
  ...entry,
  slots: "caseOnlyDeduped",
}));
