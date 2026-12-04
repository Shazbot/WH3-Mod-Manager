import {
  baseModEntries,
  CATEGORY_ROWS,
  LAND_ROWS,
  overrideModEntries,
  run,
  standardSchemas,
  unitCategories,
  landUnits,
} from "./data";
import { buildFixture, dbEntry, edge, node } from "./lib";

/** Source nodes: pack inputs, base game, tables, columns. */
export const sourceCases = async () => [
  await buildFixture({
    name: "sources-pack-inputs",
    description:
      "Pack Textbox Input (found, missing, no .pack suffix), Pack Dropdown Input, Remove Pack Source with the flow's own pack, All Enabled Mods without base game. Launch context, so flowSourcePackName is set.",
    context: "launch",
    packs: { "base_mod.pack": baseModEntries(), "override_mod.pack": overrideModEntries() },
    environment: { schemas: standardSchemas(), enabledMods: ["base_mod.pack", "override_mod.pack"] },
    runs: [
      run(
        [
          node("typed", "packedfiles", { textValue: "base_mod.pack\nmissing_mod\noverride_mod" }),
          node("dropdown", "packfilesdropdown", { selectedPack: "override_mod.pack", includeBaseGame: false }),
          node("all", "allenabledmods", { includeBaseGame: false }),
          node("without_source", "removepacksource", { selectedPack: "override_mod.pack" }),
          node("pick", "tableselection", { textValue: "land_units_tables" }),
          node("unpicked", "tableselectiondropdown", { selectedTable: "main_units_tables" }),
          node("no_pack", "packfilesdropdown", { selectedPack: "", includeBaseGame: false }),
          node("unknown_pack", "packfilesdropdown", { selectedPack: "nobody.pack", includeBaseGame: false }),
        ],
        [edge("all", "without_source"), edge("without_source", "pick"), edge("dropdown", "unpicked")],
        { flowFileName: "whmmflows\\sources", flowSourcePackName: "override_mod.pack" },
      ),
    ],
    nodes: [
      "packedfiles",
      "packfilesdropdown",
      "removepacksource",
      "allenabledmods",
      "tableselection",
      "tableselectiondropdown",
    ],
    rules: ["E4", "E5", "E8"],
  }),
  await buildFixture({
    name: "sources-base-game",
    description:
      "Pack Dropdown Input with Include Base Game, All Enabled Mods with Include Base Game (vanilla stand-in packs in <GAME>\\data), Reference Lookup including the base pack.",
    packs: { "base_mod.pack": baseModEntries() },
    dataPacks: {
      "db.pack": [
        dbEntry(landUnits, "land_units_tables", "data__", [
          ["vanilla_x", "infantry", 10, 1, 1, false, 1],
          ...LAND_ROWS.slice(0, 1),
        ]),
        dbEntry(unitCategories, "unit_categories_tables", "data__", CATEGORY_ROWS),
      ],
      "variants.pack": [],
    },
    environment: { schemas: standardSchemas(), vanillaPackNames: ["db.pack", "variants.pack"] },
    runs: [
      run(
        [
          node("dropdown", "packfilesdropdown", { selectedPack: "db.pack", includeBaseGame: true }),
          node("all", "allenabledmods", { includeBaseGame: true }),
          node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
          node("categories", "tableselectiondropdown", { selectedTable: "unit_categories_tables" }),
        ],
        [edge("dropdown", "land"), edge("all", "categories")],
      ),
    ],
    nodes: ["packfilesdropdown", "allenabledmods", "tableselectiondropdown"],
    rules: ["E4"],
  }),
];
