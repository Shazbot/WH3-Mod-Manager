import { CATEGORY_ROWS, landUnits, LAND_ROWS, mainUnits, run, standardSchemas, unitCategories } from "./data";
import { buildFixture, dbEntry, dumpNode, edge, node, saveNode, textEntry, type PackEntry } from "./lib";
import { buildOnnxModel, linearModel, preprocessorModel, tinyAddModel } from "./onnxModel";

/** `<root>` nodes of the ONNX fixtures read the flow's own pack. */
const OWN_PACK = "onnx_mod.pack";
const FLOW = { flowFileName: "whmmflows\\onnx", flowSourcePackName: OWN_PACK };

const MAIN_BUNDLE_ROWS: unknown[][] = [
  ["u_inf_a", "wh_inf_a", "1.5", 500, 1],
  ["u_inf_a2", "wh_inf_a", "2", 520, 1],
  ["u_cav_b", "wh_cav_b", "0.5", 900, 2],
  ["u_rng_c", "wh_rng_c", "3", 700, 1],
  ["u_none", "", "", 300, 1],
  ["u_ghost", "wh_missing", "4", 100, 2],
  ["u_cav_b2", "wh_cav_b", "1", 950, 2],
];

/** Packs list their files sorted by name; the reader relies on it when it picks single payloads. */
const sorted = (entries: PackEntry[]): PackEntry[] =>
  [...entries].sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));

const json = (value: unknown) => JSON.stringify(value);

const PREPROCESSOR_MANIFEST = {
  inputs: [
    { name: "main_units__recruitment_cost", type: "float32" },
    { name: "main_units__caste", type: "string" },
    { name: "land_units__damage", type: "float32" },
  ],
  categorical_missing: "0",
  output: "features",
};
const preprocessorBytes = () =>
  preprocessorModel(["main_units__recruitment_cost", "land_units__damage"], ["main_units__caste"]);

/** A bundle in `onnx_models/`: a preprocessor with string input, two models and a constant. */
const bundleEntries = (extra: PackEntry[] = []): PackEntry[] => [
  textEntry(
    "onnx_models\\models.json",
    json({
      delta_land_units__hit_points: { file: "hp.onnx" },
      land_units__speed: { file: "speed.onnx" },
      main_units__tier: { constant: 3 },
    }),
  ),
  textEntry("onnx_models\\preprocessor.json", json(PREPROCESSOR_MANIFEST)),
  { name: "onnx_models\\preprocessor.onnx", buffer: preprocessorBytes() },
  { name: "onnx_models\\hp.onnx", buffer: linearModel([0.01, 2, 0.5]) },
  { name: "onnx_models\\speed.onnx", buffer: linearModel([0.001, 0.25, 0.1]) },
  ...extra,
];

const tables = (mainRows: unknown[][] = MAIN_BUNDLE_ROWS): PackEntry[] => [
  dbEntry(landUnits, "land_units_tables", "data__", LAND_ROWS),
  dbEntry(mainUnits, "main_units_tables", "data__", mainRows),
  dbEntry(unitCategories, "unit_categories_tables", "data__", CATEGORY_ROWS),
];

const bundleNode = (id: string, config: Record<string, unknown> = {}) =>
  node(id, "onnx", {
    mode: "bundle",
    selectedPackName: "",
    rootTableName: "main_units_tables",
    reuseExistingKeys: true,
    ...config,
  });

/** One Prediction node per config, each saved. */
const bundleRun = (configs: Array<[string, Record<string, unknown>]>, extraNodes: ReturnType<typeof node>[] = []) =>
  run(
    [
      node("packs", "packedfiles", { textValue: OWN_PACK }),
      ...configs.map(([id, config]) => bundleNode(id, config)),
      ...extraNodes,
      ...configs.map(([id]) => saveNode(`save_${id}`, `out_${id}`)),
    ],
    [...configs.map(([id]) => edge("packs", id)), ...configs.map(([id]) => edge(id, `save_${id}`))],
    FLOW,
  );

export const onnxCases = async () => {
  const schemas = standardSchemas();
  const batchRows: unknown[][] = Array.from({ length: 1100 }, (_, index) => [
    `u_${String(index).padStart(4, "0")}`,
    "",
    "",
    100 + index,
    1,
  ]);
  return [
    await buildFixture({
      name: "onnx-standalone-manual",
      description:
        "ONNX Prediction, standalone mode, in a manual run (the S7-0 onnx-standalone fixture is a launch run): y = x + 10 over a column, delta and add modes with strength, a float column, N-input models, a string input, linked rows cloned under new keys, a root table with no rows, and every refusal of the node (model path, input bindings, output binding, output name).",
      packs: {
        [OWN_PACK]: sorted([
          dbEntry(landUnits, "land_units_tables", "data__", LAND_ROWS),
          dbEntry(mainUnits, "main_units_tables", "data__", MAIN_BUNDLE_ROWS),
          dbEntry(unitCategories, "unit_categories_tables", "data__", CATEGORY_ROWS),
          { name: "onnx_models\\land_units__hit_points.onnx", buffer: tinyAddModel("land_units__damage", "y", 10) },
          { name: "onnx_models\\land_units__speed.onnx", buffer: tinyAddModel("land_units__damage", "y", 0.1) },
          { name: "onnx_models\\land_units__is_ranged.onnx", buffer: tinyAddModel("land_units__damage", "y", 0) },
          {
            name: "onnx_models\\land_units__cost.onnx",
            buffer: buildOnnxModel({
              inputs: [{ name: "x", elem: "float", dims: ["batch", 2] }],
              outputs: [{ name: "y", elem: "float", dims: ["batch", 1] }],
              nodes: [{ op: "Gemm", inputs: ["x", "w"], outputs: ["y"] }],
              initializers: [{ name: "w", dims: [2, 1], floats: [2, 0.5] }],
            }),
          },
          {
            name: "onnx_models\\land_units__category.onnx",
            buffer: buildOnnxModel({
              inputs: [{ name: "s", elem: "string", dims: ["batch", 1] }],
              outputs: [{ name: "y", elem: "float", dims: ["batch", 1] }],
              nodes: [{ op: "Cast", inputs: ["s"], outputs: ["y"], attrs: [{ name: "to", int: 1 }] }],
            }),
          },
          {
            name: "onnx_models\\two_outputs.onnx",
            buffer: buildOnnxModel({
              inputs: [{ name: "land_units__damage", elem: "float", dims: ["batch", 1] }],
              outputs: [
                { name: "y", elem: "float", dims: ["batch", 1] },
                { name: "z", elem: "float", dims: ["batch", 1] },
              ],
              nodes: [
                { op: "Identity", inputs: ["land_units__damage"], outputs: ["y"] },
                { op: "Identity", inputs: ["land_units__damage"], outputs: ["z"] },
              ],
            }),
          },
          { name: "onnx_models\\not_a_model.onnx", buffer: Buffer.from("this is not a protobuf") },
          {
            name: "onnx_models\\int_input.onnx",
            buffer: buildOnnxModel({
              inputs: [{ name: "i", elem: "int64", dims: ["batch", 1] }],
              outputs: [{ name: "y", elem: "float", dims: ["batch", 1] }],
              nodes: [{ op: "Cast", inputs: ["i"], outputs: ["y"], attrs: [{ name: "to", int: 1 }] }],
            }),
          },
        ]),
      },
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: OWN_PACK }),
            ...(
              [
                [
                  "sa_replace",
                  { standaloneModelPath: "onnx_models/land_units__hit_points.onnx", standaloneOutputName: "y" },
                ],
                ["sa_default_output", { standaloneModelPath: "onnx_models/land_units__hit_points.onnx" }],
                [
                  "sa_delta",
                  {
                    standaloneModelPath: "onnx_models/land_units__hit_points.onnx",
                    outputBindings: { standalone: { mode: "delta", strength: 0.5 } },
                    strength: 3,
                  },
                ],
                [
                  "sa_add_global_strength",
                  {
                    standaloneModelPath: "onnx_models/land_units__hit_points.onnx",
                    outputBindings: { standalone: { mode: "add", roundPrediction: true } },
                    strength: 7,
                  },
                ],
                ["sa_float", { standaloneModelPath: "onnx_models/land_units__speed.onnx" }],
                [
                  "sa_two_features",
                  {
                    standaloneModelPath: "onnx_models/land_units__cost.onnx",
                    standaloneInputBindings: {
                      x: [
                        { kind: "column", tableName: "land_units_tables", column: "damage", path: [] },
                        { kind: "column", tableName: "land_units_tables", column: "hit_points", path: [] },
                      ],
                    },
                  },
                ],
                [
                  "sa_string_constant",
                  {
                    standaloneModelPath: "onnx_models/land_units__category.onnx",
                    standaloneInputBindings: { s: [{ kind: "constant", value: "2.5" }] },
                    outputBindings: { standalone: { column: "cost" } },
                  },
                ],
                [
                  "sa_linked",
                  {
                    rootTableName: "main_units_tables",
                    standaloneModelPath: "onnx_models/land_units__hit_points.onnx",
                    outputBindings: {
                      standalone: {
                        path: [
                          {
                            tableName: "main_units_tables",
                            column: "land_unit",
                            targetTable: "land_units_tables",
                            targetColumn: "key",
                          },
                        ],
                      },
                    },
                  },
                ],
                [
                  "sa_linked_noreuse",
                  {
                    rootTableName: "main_units_tables",
                    reuseExistingKeys: false,
                    standaloneModelPath: "onnx_models/land_units__hit_points.onnx",
                    outputBindings: {
                      standalone: {
                        path: [
                          {
                            tableName: "main_units_tables",
                            column: "land_unit",
                            targetTable: "land_units_tables",
                            targetColumn: "key",
                          },
                        ],
                      },
                    },
                  },
                ],
                [
                  "sa_no_rows",
                  { rootTableName: "keyless_tables", standaloneModelPath: "onnx_models/land_units__hit_points.onnx" },
                ],
              ] as Array<[string, Record<string, unknown>]>
            ).map(([id, config]) =>
              node(id, "onnx", {
                mode: "standalone",
                selectedPackName: "",
                rootTableName: "land_units_tables",
                ...config,
              }),
            ),
            ...(
              [
                ["sa_err_missing", { standaloneModelPath: "onnx_models/not_there.onnx" }],
                ["sa_err_empty_path", { standaloneModelPath: "  " }],
                ["sa_err_absolute", { standaloneModelPath: "C:/models/a.onnx" }],
                ["sa_err_rooted", { standaloneModelPath: "/models/a.onnx" }],
                ["sa_err_unsafe", { standaloneModelPath: "onnx_models/../x.onnx" }],
                ["sa_err_garbage", { standaloneModelPath: "onnx_models/not_a_model.onnx" }],
                [
                  "sa_err_two_outputs",
                  { standaloneModelPath: "onnx_models/two_outputs.onnx", standaloneOutputName: "nope" },
                ],
                ["sa_err_int_input", { standaloneModelPath: "onnx_models/int_input.onnx" }],
                ["sa_err_unresolved", { standaloneModelPath: "onnx_models/land_units__cost.onnx" }],
                [
                  "sa_err_type_mismatch",
                  {
                    standaloneModelPath: "onnx_models/land_units__hit_points.onnx",
                    standaloneInputBindings: {
                      land_units__damage: [
                        { kind: "column", tableName: "land_units_tables", column: "category", path: [] },
                      ],
                    },
                  },
                ],
                [
                  "sa_err_missing_column",
                  {
                    standaloneModelPath: "onnx_models/land_units__hit_points.onnx",
                    standaloneInputBindings: {
                      land_units__damage: [
                        { kind: "column", tableName: "land_units_tables", column: "nothing", path: [] },
                      ],
                    },
                  },
                ],
                [
                  "sa_err_stale_path",
                  {
                    standaloneModelPath: "onnx_models/land_units__hit_points.onnx",
                    standaloneInputBindings: {
                      land_units__damage: [
                        {
                          kind: "column",
                          tableName: "land_units_tables",
                          column: "damage",
                          path: [
                            {
                              tableName: "x_tables",
                              column: "a",
                              targetTable: "land_units_tables",
                              targetColumn: "key",
                            },
                          ],
                        },
                      ],
                    },
                  },
                ],
                [
                  "sa_err_constant",
                  {
                    standaloneModelPath: "onnx_models/land_units__hit_points.onnx",
                    standaloneInputBindings: { land_units__damage: [{ kind: "constant", value: "abc" }] },
                  },
                ],
                [
                  "sa_err_no_column",
                  {
                    standaloneModelPath: "onnx_models/land_units__hit_points.onnx",
                    outputBindings: { standalone: { column: "" } },
                  },
                ],
                [
                  "sa_err_output_path",
                  {
                    rootTableName: "main_units_tables",
                    standaloneModelPath: "onnx_models/land_units__hit_points.onnx",
                  },
                ],
                [
                  "sa_err_output_text",
                  {
                    standaloneModelPath: "onnx_models/land_units__hit_points.onnx",
                    outputBindings: { standalone: { column: "category" } },
                  },
                ],
                ["sa_err_boolean", { standaloneModelPath: "onnx_models/land_units__is_ranged.onnx" }],
                ["sa_err_strength", { standaloneModelPath: "onnx_models/land_units__hit_points.onnx", strength: "x" }],
                [
                  "sa_err_pack",
                  { selectedPackName: "missing.pack", standaloneModelPath: "onnx_models/land_units__hit_points.onnx" },
                ],
              ] as Array<[string, Record<string, unknown>]>
            ).map(([id, config]) =>
              node(id, "onnx", {
                mode: "standalone",
                selectedPackName: "",
                rootTableName: "land_units_tables",
                ...config,
              }),
            ),
            saveNode("save_replace", "sa_replace"),
            saveNode("save_delta", "sa_delta"),
            saveNode("save_float", "sa_float"),
            saveNode("save_linked", "sa_linked"),
            saveNode("save_linked_noreuse", "sa_linked_noreuse"),
            saveNode("save_two", "sa_two"),
            saveNode("save_string", "sa_string"),
            dumpNode("dump_default", "sa_default"),
            dumpNode("dump_add", "sa_add"),
          ],
          [
            ...[
              "sa_replace",
              "sa_default_output",
              "sa_delta",
              "sa_add_global_strength",
              "sa_float",
              "sa_two_features",
              "sa_string_constant",
              "sa_linked",
              "sa_linked_noreuse",
              "sa_no_rows",
              "sa_err_missing",
              "sa_err_empty_path",
              "sa_err_absolute",
              "sa_err_rooted",
              "sa_err_unsafe",
              "sa_err_garbage",
              "sa_err_two_outputs",
              "sa_err_int_input",
              "sa_err_unresolved",
              "sa_err_type_mismatch",
              "sa_err_missing_column",
              "sa_err_stale_path",
              "sa_err_constant",
              "sa_err_no_column",
              "sa_err_output_path",
              "sa_err_output_text",
              "sa_err_boolean",
              "sa_err_strength",
              "sa_err_pack",
            ].map((id) => edge("packs", id)),
            edge("sa_replace", "save_replace"),
            edge("sa_delta", "save_delta"),
            edge("sa_float", "save_float"),
            edge("sa_linked", "save_linked"),
            edge("sa_linked_noreuse", "save_linked_noreuse"),
            edge("sa_two_features", "save_two"),
            edge("sa_string_constant", "save_string"),
            edge("sa_default_output", "dump_default"),
            edge("sa_add_global_strength", "dump_add"),
          ],
          FLOW,
        ),
      ],
      nodes: ["onnx", "packedfiles", "savechanges", "dumptotsv"],
      rules: ["E10"],
    }),
    await buildFixture({
      name: "onnx-bundle",
      description:
        "ONNX Prediction, bundle mode: a preprocessor with a string input (cast to float inside the model), two file models and a constant, inputs inferred from the schema through a reference path, the delta model written into linked land_units rows (shared rows cloned with _whmm_ keys, solely owned rows keeping their key, a missing reference skipped), delta strength and per-output overrides, output modes, rounding, disabled outputs, the explicit source pack and reuseExistingKeys off.",
      packs: { [OWN_PACK]: sorted([...tables(), ...bundleEntries()]) },
      environment: { schemas },
      runs: [
        bundleRun([
          ["b_default", {}],
          ["b_noreuse", { reuseExistingKeys: false }],
          ["b_strength", { strength: 0.25 }],
          [
            "b_overrides",
            {
              strength: 2,
              outputBindings: {
                land_units__speed: { mode: "add", strength: 9 },
                main_units__tier: { mode: "delta", roundPrediction: true, strength: 1.5 },
              },
            },
          ],
          [
            "b_hp_only",
            { outputBindings: { land_units__speed: { enabled: false }, main_units__tier: { enabled: false } } },
          ],
          ["b_selected_pack", { selectedPackName: OWN_PACK }],
          [
            "b_explicit_bindings",
            {
              inputBindings: {
                main_units__recruitment_cost: {
                  kind: "column",
                  tableName: "main_units_tables",
                  column: "recruitment_cost",
                  path: [],
                  missingAsNaN: false,
                },
                main_units__caste: { kind: "constant", value: "2" },
                land_units__damage: {
                  kind: "reference-present",
                  tableName: "land_units_tables",
                  path: [
                    {
                      tableName: "main_units_tables",
                      column: "land_unit",
                      targetTable: "land_units_tables",
                      targetColumn: "key",
                    },
                  ],
                },
              },
            },
          ],
          [
            "b_present_bindings",
            {
              inputBindings: {
                main_units__recruitment_cost: {
                  kind: "column-present",
                  tableName: "main_units_tables",
                  column: "land_unit",
                  path: [],
                },
                main_units__caste: {
                  kind: "column",
                  tableName: "land_units_tables",
                  column: "category",
                  path: [
                    {
                      tableName: "main_units_tables",
                      column: "land_unit",
                      targetTable: "land_units_tables",
                      targetColumn: "key",
                    },
                  ],
                },
                land_units__damage: { kind: "constant", value: "4.5" },
              },
            },
          ],
        ]),
      ],
      nodes: ["onnx", "packedfiles", "savechanges"],
      rules: ["E10"],
    }),
    await buildFixture({
      name: "onnx-batching",
      description:
        "ONNX Prediction over 1100 rows: three batches of the default size (512, 512, 76), a model with a fixed batch dimension that divides the rows, one that does not, a preprocessor with a fixed batch dimension that conflicts with the model's, and a constant-only bundle.",
      packs: {
        [OWN_PACK]: sorted([
          ...tables(batchRows),
          textEntry("onnx_models\\models.json", json({ main_units__tier: { file: "batch_model.onnx" } })),
          textEntry("onnx_models\\models_fixed.json", json({ main_units__tier: { file: "fixed5.onnx" } })),
          textEntry("onnx_models\\models_uneven.json", json({ main_units__tier: { file: "fixed7.onnx" } })),
          textEntry("onnx_models\\models_conflict.json", json({ main_units__tier: { file: "fixed5.onnx" } })),
          textEntry("onnx_models\\models_const.json", json({ main_units__tier: { constant: 2.5 } })),
          textEntry(
            "onnx_models\\preprocessor.json",
            json({
              inputs: [{ name: "main_units__recruitment_cost", type: "float32" }],
              categorical_missing: "0",
              output: "features",
            }),
          ),
          { name: "onnx_models\\preprocessor.onnx", buffer: preprocessorModel(["main_units__recruitment_cost"], []) },
          {
            name: "onnx_models\\preprocessor_fixed3.onnx",
            buffer: preprocessorModel(["main_units__recruitment_cost"], [], { batch: 3 }),
          },
          { name: "onnx_models\\batch_model.onnx", buffer: linearModel([0.5]) },
          { name: "onnx_models\\fixed5.onnx", buffer: linearModel([0.5], { batch: 5 }) },
          { name: "onnx_models\\fixed7.onnx", buffer: linearModel([0.5], { batch: 7 }) },
        ]),
      },
      environment: { schemas },
      runs: [
        bundleRun([
          ["bt_dynamic", {}],
          ["bt_fixed", { modelsManifestPath: "onnx_models/models_fixed.json" }],
          ["bt_uneven", { modelsManifestPath: "onnx_models/models_uneven.json" }],
          [
            "bt_conflict",
            {
              modelsManifestPath: "onnx_models/models_conflict.json",
              preprocessorModelPath: "onnx_models/preprocessor_fixed3.onnx",
            },
          ],
          ["bt_constant", { modelsManifestPath: "onnx_models/models_const.json" }],
        ]),
      ],
      nodes: ["onnx", "packedfiles", "savechanges"],
      rules: ["E10"],
    }),
  ];
};
