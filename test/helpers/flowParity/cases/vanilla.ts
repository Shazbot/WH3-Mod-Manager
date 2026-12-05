import { landUnits, mainUnits, LAND_ROWS, MAIN_ROWS, run, standardSchemas } from "./data";
import { buildFixture, dbEntry, edge, node, saveNode, textEntry } from "./lib";

/** Vanilla stand-ins served by the test-only vanilla pack index (`vanillaIndexMock.ts`). */
export const vanillaCases = async () => {
  const schemas = standardSchemas();
  return [
    await buildFixture({
      name: "vanilla-index-narrowing-and-targets",
      description:
        "With a vanilla pack index (three vanilla stand-in packs, test-only mock in vanillaIndexMock.ts): Edit Text File finds the winning file among vanilla packs and mods (a mod copy of a vanilla file beats the vanilla one; a vanilla-only file is edited from its vanilla pack, a variant mesh file from another vanilla pack). The table node over All Enabled Mods shows the mod rows only: vanilla DB tables come from the vanilla DB cache on disk, which a test cannot provide (left for the real-corpus step).",
      packs: {
        "text_mod.pack": [
          dbEntry(landUnits, "land_units_tables", "zz_mod", [["wh_mod_only", "infantry", 1, 1, 1, false, 1]]),
          textEntry("ui\\layout\\shared.xml", '<root><panel id="from_mod"/></root>'),
        ],
      },
      dataPacks: {
        "db.pack": [
          dbEntry(landUnits, "land_units_tables", "data__", LAND_ROWS.slice(0, 2)),
          dbEntry(mainUnits, "main_units_tables", "data__", MAIN_ROWS.slice(0, 2)),
        ],
        "variants.pack": [
          textEntry(
            "variantmeshes\\a.variantmeshdefinition",
            '<VARIANT_MESH><SLOT name="head"><MESH model="old"/></SLOT></VARIANT_MESH>',
          ),
        ],
        "ui.pack": [
          textEntry("ui\\layout\\shared.xml", '<root><panel id="from_vanilla"/></root>'),
          textEntry("ui\\layout\\only_vanilla.xml", '<root><panel id="v"/></root>'),
        ],
      },
      environment: { schemas, vanillaPackNames: ["db.pack", "variants.pack", "ui.pack"] },
      runs: [
        run(
          [
            node("all", "allenabledmods", { includeBaseGame: true }),
            node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
            node("edit", "edittextfile", {
              textFileRules: [
                {
                  id: "v1",
                  targetMatch: "name",
                  target: "a.variantmeshdefinition",
                  mode: "xml",
                  selector: 'SLOT[name="head"] MESH',
                  operation: "setAttribute",
                  attributeName: "model",
                  value: "new",
                },
                {
                  id: "v2",
                  targetMatch: "name",
                  target: "shared.xml",
                  mode: "xml",
                  selector: "panel",
                  operation: "setAttribute",
                  attributeName: "edited",
                  value: "1",
                },
                {
                  id: "v3",
                  targetMatch: "name",
                  target: "only_vanilla.xml",
                  mode: "text",
                  selector: 'id="v"',
                  operation: "replace",
                  value: 'id="v2"',
                },
              ],
              textFileFormatter: "none",
            }),
            saveNode("save_land", "vanilla_land"),
            saveNode("save_edit", "vanilla_edit"),
          ],
          [edge("all", "land"), edge("all", "edit"), edge("land", "save_land"), edge("edit", "save_edit")],
        ),
      ],
      nodes: ["allenabledmods", "tableselectiondropdown", "edittextfile", "savechanges"],
      rules: ["E10"],
    }),
    await buildFixture({
      name: "vanilla-index-text-targets",
      description:
        "With a vanilla pack index (three vanilla stand-in packs, test-only mock in vanillaIndexMock.ts): Edit Text File (text rules only; the XML rules of the sibling fixture are step 3) finds the winning file among vanilla packs and mods (a mod copy of a vanilla file beats the vanilla one; a vanilla-only file is edited from its vanilla pack, a variant mesh file from another vanilla pack). The table node over All Enabled Mods shows the mod rows only: vanilla DB tables come from the vanilla DB cache on disk, which a test cannot provide (left for the real-corpus step).",
      packs: {
        "text_mod.pack": [
          dbEntry(landUnits, "land_units_tables", "zz_mod", [["wh_mod_only", "infantry", 1, 1, 1, false, 1]]),
          textEntry("ui\\layout\\shared.xml", '<root><panel id="from_mod"/></root>'),
        ],
      },
      dataPacks: {
        "db.pack": [
          dbEntry(landUnits, "land_units_tables", "data__", LAND_ROWS.slice(0, 2)),
          dbEntry(mainUnits, "main_units_tables", "data__", MAIN_ROWS.slice(0, 2)),
        ],
        "variants.pack": [
          textEntry(
            "variantmeshes\\a.variantmeshdefinition",
            '<VARIANT_MESH><SLOT name="head"><MESH model="old"/></SLOT></VARIANT_MESH>',
          ),
        ],
        "ui.pack": [
          textEntry("ui\\layout\\shared.xml", '<root><panel id="from_vanilla"/></root>'),
          textEntry("ui\\layout\\only_vanilla.xml", '<root><panel id="v"/></root>'),
        ],
      },
      environment: { schemas, vanillaPackNames: ["db.pack", "variants.pack", "ui.pack"] },
      runs: [
        run(
          [
            node("all", "allenabledmods", { includeBaseGame: true }),
            node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
            node("edit", "edittextfile", {
              textFileRules: [
                {
                  id: "v1",
                  targetMatch: "name",
                  target: "a.variantmeshdefinition",
                  mode: "text",
                  selector: 'model="old"',
                  operation: "replace",
                  value: 'model="new"',
                },
                {
                  id: "v2",
                  targetMatch: "name",
                  target: "shared.xml",
                  mode: "text",
                  selector: "from_mod",
                  operation: "replace",
                  value: "edited_mod",
                },
                {
                  id: "v2b",
                  targetMatch: "name",
                  target: "shared.xml",
                  mode: "text",
                  selector: "from_vanilla",
                  operation: "replace",
                  value: "never",
                  required: true,
                },
                {
                  id: "v3",
                  targetMatch: "path",
                  target: "ui\\layout\\only_vanilla.xml",
                  mode: "text",
                  selector: 'id="v"',
                  operation: "replace",
                  value: 'id="v2"',
                },
                {
                  id: "v4",
                  targetMatch: "regex",
                  target: "^ui\\\\layout\\\\only_",
                  mode: "text",
                  selector: "<root>",
                  operation: "insertAfter",
                  value: "<!--r-->",
                },
              ],
              textFileFormatter: "none",
            }),
            saveNode("save_land", "vanilla_land"),
            saveNode("save_edit", "vanilla_edit"),
          ],
          [edge("all", "land"), edge("all", "edit"), edge("land", "save_land"), edge("edit", "save_edit")],
        ),
      ],
      nodes: ["allenabledmods", "tableselectiondropdown", "edittextfile", "savechanges"],
      rules: ["E10"],
    }),
  ];
};
