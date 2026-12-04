import { readFileSync } from "node:fs";
import path from "node:path";

import { baseModEntries, LAND_ROWS, landUnits, MAIN_ROWS, mainUnits, run, standardSchemas } from "./data";
import { buildFixture, col, dbEntry, dumpNode, edge, node, saveNode, schemaOf, textEntry } from "./lib";
import { tinyAddModel } from "./onnxModel";

const exampleTemplate = () =>
  readFileSync(path.resolve(process.cwd(), "docs", "examples", "native-patch-flow", "data-only.wh3patchtemplate.json"));

const TEMPLATE_PATH = "whmm_patch_templates/data-only.wh3patchtemplate.json";

const factionSetItems = schemaOf([
  col("id", "I32", { key: true }),
  col("unit_ref", "StringU8", { ref: ["main_units_tables", "unit"] }),
  col("label", "StringU8"),
]);

export const specialCases = async () => {
  const schemas = standardSchemas();
  return [
    await buildFixture({
      name: "native-patch-flow",
      description:
        "Native Patch node (launch context, template in the flow's own pack): table rows from Custom Rows Input with a Custom Schema node, the same rows with the schema taken from the template through a schema connection (E3/E9: the schema edge is not a dependency), a terminal patch node, two edges into one table socket (error), a template outside whmm_patch_templates (error), an unknown binding (error) and empty rows (empty selection).",
      context: "launch",
      packs: {
        "patch_mod.pack": [textEntry(`whmm_patch_templates\\${TEMPLATE_PATH.split("/")[1]}`, exampleTemplate())],
      },
      environment: { schemas },
      runs: [
        run(
          [
            node("schema", "customschema", {}),
            node("rows", "customrowsinput", {}),
            node("patch", "nativepatch", {}),
            node("schema_from_template", "customrowsinput", {}),
            node("patch_from_template", "nativepatch", {}),
            node("rows_duplicate", "customrowsinput", {}),
            node("schema_duplicate", "customschema", {}),
            node("patch_duplicate", "nativepatch", {}),
            node("rows_empty", "customrowsinput", {}),
            node("patch_empty", "nativepatch", {}),
            node("patch_bad_path", "nativepatch", {}),
            saveNode("save_patch", "native_patch_out"),
            saveNode("save_patch_template", "native_patch_template_out"),
          ],
          [
            edge("schema", "rows", "output", "input"),
            edge("rows", "patch", "output", "input-table:mappings"),
            edge("patch", "save_patch"),
            edge("patch_from_template", "schema_from_template", "output-schema:mappings", "input-schema"),
            edge("schema_from_template", "patch_from_template", "output", "input-table:mappings"),
            edge("patch_from_template", "save_patch_template"),
            edge("schema_duplicate", "rows_duplicate", "output", "input"),
            edge("rows_duplicate", "patch_duplicate", "output", "input-table:mappings"),
            edge("rows_duplicate", "patch_duplicate", "output", "input-table:mappings"),
            edge("schema", "rows_empty", "output", "input"),
            edge("rows_empty", "patch_empty", "output", "input-table:mappings"),
            edge("schema", "patch_bad_path", "output", "input-table:mappings"),
          ],
          {
            flowFileName: "whmmflows\\native_patch",
            flowSourcePackName: "patch_mod.pack",
            nodeConfigs: {
              schema: {
                schemaColumns: [
                  { name: "flag", type: "StringU8" },
                  { name: "unit_set", type: "StringU8" },
                ],
              },
              schema_duplicate: {
                schemaColumns: [
                  { name: "flag", type: "StringU8" },
                  { name: "unit_set", type: "StringU8" },
                ],
              },
              rows: {
                tableName: "mapping_rows",
                customRows: [
                  { flag: "alpha", unit_set: "set_a" },
                  { flag: "alpha", unit_set: "set_b" },
                ],
              },
              schema_from_template: { tableName: "mapping_rows_2", customRows: [{ flag: "beta", unit_set: "set_c" }] },
              rows_duplicate: { tableName: "mapping_rows_3", customRows: [{ flag: "gamma", unit_set: "set_d" }] },
              rows_empty: { tableName: "mapping_rows_4", customRows: [] },
              patch: {
                selectedPackName: "",
                templatePath: TEMPLATE_PATH,
                scalarValues: {},
                scalarOptionBindings: {},
                tableBindings: ["mappings"],
              },
              patch_from_template: {
                selectedPackName: "",
                templatePath: TEMPLATE_PATH,
                scalarValues: {},
                scalarOptionBindings: {},
                tableBindings: ["mappings"],
              },
              patch_duplicate: {
                selectedPackName: "",
                templatePath: TEMPLATE_PATH,
                scalarValues: {},
                scalarOptionBindings: {},
                tableBindings: ["mappings"],
              },
              patch_empty: {
                selectedPackName: "",
                templatePath: TEMPLATE_PATH,
                scalarValues: {},
                scalarOptionBindings: {},
                tableBindings: ["mappings"],
              },
              patch_bad_path: {
                selectedPackName: "",
                templatePath: "elsewhere/x.wh3patchtemplate.json",
                scalarValues: {},
                scalarOptionBindings: {},
                tableBindings: ["mappings"],
              },
            },
          },
        ),
      ],
      nodes: ["nativepatch", "customschema", "customrowsinput", "savechanges"],
      rules: ["E3", "E9", "E10"],
    }),
    await buildFixture({
      name: "deep-clone",
      description:
        "Deep Clone: a main_units row cloned with its forward land unit and its reverse faction_set_items rows (a table with synthetic numeric ids, so random ids are drawn from the pinned Math.random stream), name template and modders prefix, a variant axis with an override, no clone plan (error), an empty input, and a generated loc table switched off.",
      packs: {
        "clone_mod.pack": [
          ...baseModEntries().slice(0, 2),
          dbEntry(factionSetItems, "faction_set_items_tables", "data__", [
            [11, "u_inf_a", "first item"],
            [12, "u_inf_a", "second item"],
            [13, "u_cav_b", "other unit"],
          ]),
        ],
      },
      environment: {
        schemas: { ...schemas, faction_set_items_tables: [factionSetItems] },
        moddersPrefix: "zz_",
      },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "clone_mod.pack" }),
            node("main", "tableselection", { textValue: "main_units_tables" }),
            node("nothing", "tableselection", { textValue: "nothing_tables" }),
            node("clone", "deepclone", {
              cloneTree: {
                table: "main_units_tables",
                keyColumn: "unit",
                linkColumn: "",
                direction: "forward",
                selected: true,
                children: [
                  {
                    table: "land_units_tables",
                    keyColumn: "key",
                    linkColumn: "land_unit",
                    direction: "forward",
                    selected: true,
                    children: [],
                  },
                  {
                    table: "faction_set_items_tables",
                    keyColumn: "id",
                    linkColumn: "unit_ref",
                    direction: "reverse",
                    selected: true,
                    children: [],
                  },
                ],
              },
              nameTemplate: "{original}{variant}",
              useModdersPrefix: true,
              moddersPrefix: "",
              variantAxes: [
                {
                  id: "axis_shield",
                  kind: "list",
                  values: [
                    { id: "plain", suffix: "_plain", overrides: [] },
                    {
                      id: "heavy",
                      suffix: "_heavy",
                      overrides: [{ table: "land_units_tables", column: "hit_points", value: "999" }],
                    },
                  ],
                },
              ],
              columnOverrides: [{ table: "main_units_tables", column: "caste", value: "cloned" }],
              generateLoc: false,
              autoFollowReferences: false,
            }),
            node("no_plan", "deepclone", { cloneTree: undefined }),
            node("empty_input", "deepclone", {
              cloneTree: {
                table: "main_units_tables",
                keyColumn: "unit",
                linkColumn: "",
                direction: "forward",
                selected: true,
                children: [],
              },
              generateLoc: false,
              autoFollowReferences: false,
            }),
            saveNode("save_clone", "deep_clone_out"),
            dumpNode("dump_clone", "deep_clone"),
          ],
          [
            edge("packs", "main"),
            edge("packs", "nothing"),
            edge("main", "clone"),
            edge("main", "no_plan"),
            edge("nothing", "empty_input"),
            edge("clone", "save_clone"),
            edge("clone", "dump_clone"),
          ],
        ),
      ],
      nodes: ["deepclone", "tableselection", "packedfiles", "savechanges", "dumptotsv"],
      rules: ["E10"],
    }),
    await buildFixture({
      name: "onnx-standalone",
      description:
        "ONNX Prediction, standalone mode, with a hand-encoded model (y = x + 10, float32) read from the flow's own pack: the land_units hit_points column is replaced by damage + 10, and a model file that is missing (error). Bundle mode (preprocessor plus several models) is not covered: it needs string tensors and a manifest set that cannot be hand-built without a real bundle.",
      context: "launch",
      packs: {
        "onnx_mod.pack": [
          dbEntry(landUnits, "land_units_tables", "data__", LAND_ROWS),
          { name: "onnx_models\\land_units__hit_points.onnx", buffer: tinyAddModel("land_units__damage", "y", 10) },
        ],
      },
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "onnx_mod.pack" }),
            node("predict", "onnx", {
              mode: "standalone",
              selectedPackName: "",
              rootTableName: "land_units_tables",
              reuseExistingKeys: true,
              standaloneModelPath: "onnx_models/land_units__hit_points.onnx",
              standaloneOutputName: "y",
              standaloneInputBindings: {},
              outputBindings: {},
              strength: 1,
            }),
            node("missing_model", "onnx", {
              mode: "standalone",
              selectedPackName: "",
              rootTableName: "land_units_tables",
              standaloneModelPath: "onnx_models/not_there.onnx",
              standaloneOutputName: "y",
            }),
            saveNode("save_predict", "onnx_out"),
            dumpNode("dump_predict", "onnx_predict"),
          ],
          [
            edge("packs", "predict"),
            edge("packs", "missing_model"),
            edge("predict", "save_predict"),
            edge("predict", "dump_predict"),
          ],
          { flowFileName: "whmmflows\\onnx", flowSourcePackName: "onnx_mod.pack" },
        ),
      ],
      nodes: ["onnx", "packedfiles", "savechanges", "dumptotsv"],
      rules: ["E10"],
    }),
  ];
};
