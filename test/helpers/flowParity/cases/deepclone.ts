import type { DBVersion } from "../../../../src/packFileTypes";
import { run } from "./data";
import { buildFixture, col, dbEntry, edge, locBytes, node, saveNode, schemaOf, textEntry } from "./lib";
import type { PackEntry } from "./lib";

/**
 * The schemas every Deep Clone fixture shares (the reference graph TypeScript derives from them is built once per process,
 * so a second set would not be seen): the units of `test/nodeGraph/deepClone*.node.test.ts`.
 */
const withExtras = (schema: DBVersion, extras: Partial<DBVersion> & { paths?: Record<string, string> }): DBVersion => {
  const { paths, ...rest } = extras;
  return {
    ...schema,
    ...rest,
    fields: schema.fields.map((field) =>
      paths?.[field.name] ? { ...field, is_filename: true, filename_relative_path: paths[field.name] } : field,
    ),
  } as DBVersion;
};

const locField = {
  name: "onscreen_name",
  field_type: "StringU8",
  is_key: false,
  default_value: "",
  is_filename: false,
  is_reference: [],
  description: "",
  ca_order: 0,
  is_bitwise: 0,
  enum_values: {},
};

export const deepCloneSchemas = (): Record<string, DBVersion[]> => ({
  main_units_tables: [
    withExtras(
      schemaOf([
        col("unit", "StringU8", { key: true }),
        col("land_unit", "StringU8", { ref: ["land_units_tables", "key"] }),
        col("caste", "StringU8", { ref: ["unit_castes_tables", "caste"] }),
        col("cost", "I32"),
      ]),
      {
        paths: {
          unit: "ui/units/minspec_portholes/%.png;ui/units/minspec_portholes/%_mask1.png;ui/units/minspec_portholes/%_mask2.png",
        },
        localised_fields: [locField],
        localised_key_order: [0],
      } as Partial<DBVersion>,
    ),
  ],
  land_units_tables: [
    schemaOf([
      col("key", "StringU8", { key: true }),
      col("shield", "StringU8"),
      col("man_entity", "StringU8", { ref: ["unit_stats_land_tables", "key"] }),
    ]),
  ],
  unit_stats_land_tables: [
    schemaOf([col("key", "StringU8", { key: true }), col("attack", "I32"), col("speed", "F32")]),
  ],
  unit_castes_tables: [schemaOf([col("caste", "StringU8", { key: true }), col("label", "StringU8")])],
  units_to_groupings_tables: [
    schemaOf([col("unit", "StringU8", { ref: ["main_units_tables", "unit"] }), col("grouping", "StringU8")]),
  ],
  unit_permissions_tables: [
    schemaOf([col("unit", "StringU8", { ref: ["main_units_tables", "unit"] }), col("faction", "StringU8")]),
  ],
  main_unit_ownership_content_pack_junctions_tables: [
    schemaOf([col("unit", "StringU8", { ref: ["main_units_tables", "unit"] }), col("content_pack", "StringU8")]),
  ],
  land_units_to_abilities_tables: [
    schemaOf([
      col("land_unit", "StringU8", { key: true, ref: ["land_units_tables", "key"] }),
      col("ability", "StringU8", { key: true }),
    ]),
  ],
  building_units_allowed_tables: [
    schemaOf([
      col("key", "StringU8", { key: true }),
      col("unit", "StringU8", { ref: ["main_units_tables", "unit"] }),
      col("building", "StringU8"),
    ]),
  ],
  variants_tables: [
    withExtras(
      schemaOf(
        [
          col("variant_name", "StringU8", { key: true }),
          col("tech_folder", "StringU8"),
          col("variant_filename", "StringU8"),
        ],
        6,
      ),
      {
        paths: {
          tech_folder: "%/*",
          variant_filename: "variantmeshes/variantmeshdefinitions/%.variantmeshdefinition",
        },
      },
    ),
  ],
});

const schemaOfTable = (table: string): DBVersion => deepCloneSchemas()[table][0];

/** The data of `createTableFiles` in `deepClone.node.test.ts`. */
export const deepCloneUnitEntries = (): PackEntry[] => [
  dbEntry(schemaOfTable("main_units_tables"), "main_units_tables", "data__", [
    ["emp_spearmen", "emp_spearmen_land", "melee_infantry", 500],
    ["other_unit", "other_land", "melee_infantry", 300],
    ["emp_spearmen_veteran", "emp_spearmen_land", "melee_infantry", 700],
  ]),
  dbEntry(schemaOfTable("land_units_tables"), "land_units_tables", "data__", [
    ["emp_spearmen_land", "0", "emp_spearmen_stats"],
    ["other_land", "0", "other_stats"],
  ]),
  dbEntry(schemaOfTable("unit_stats_land_tables"), "unit_stats_land_tables", "data__", [
    ["emp_spearmen_stats", 12, 1.5],
    ["other_stats", 9, 2.25],
  ]),
  dbEntry(schemaOfTable("unit_castes_tables"), "unit_castes_tables", "data__", [["melee_infantry", "Melee Infantry"]]),
  dbEntry(schemaOfTable("units_to_groupings_tables"), "units_to_groupings_tables", "data__", [
    ["emp_spearmen", "empire_core"],
  ]),
  dbEntry(schemaOfTable("unit_permissions_tables"), "unit_permissions_tables", "data__", [
    ["emp_spearmen", "emp_empire"],
    ["emp_spearmen", "emp_secessionists"],
    ["other_unit", "emp_empire"],
  ]),
  dbEntry(
    schemaOfTable("main_unit_ownership_content_pack_junctions_tables"),
    "main_unit_ownership_content_pack_junctions_tables",
    "data__",
    [["emp_spearmen", "base_game"]],
  ),
  dbEntry(schemaOfTable("land_units_to_abilities_tables"), "land_units_to_abilities_tables", "data__", [
    ["emp_spearmen_land", "wall_defence"],
    ["other_land", "charge_defence"],
  ]),
  dbEntry(schemaOfTable("building_units_allowed_tables"), "building_units_allowed_tables", "data__", [
    ["12345", "emp_spearmen", "emp_barracks"],
  ]),
];

const hop = (
  table: string,
  keyColumn: string,
  linkColumn: string,
  direction: "forward" | "reverse",
  selected: boolean,
  children: unknown[] = [],
  extra: Record<string, unknown> = {},
) => ({ table, keyColumn, linkColumn, direction, selected, children, ...extra });

export const unitTree = (options: { cloneCaste?: boolean; reverseUnchecked?: boolean } = {}) =>
  hop("main_units_tables", "unit", "", "forward", true, [
    hop("land_units_tables", "key", "land_unit", "forward", true, [
      hop("unit_stats_land_tables", "key", "man_entity", "forward", true),
    ]),
    hop("unit_castes_tables", "caste", "caste", "forward", options.cloneCaste ?? false),
    hop("units_to_groupings_tables", "", "unit", "reverse", true),
    ...(options.reverseUnchecked ? [hop("unit_permissions_tables", "", "unit", "reverse", false)] : []),
  ]);

const base = (extra: Record<string, unknown> = {}) => ({
  cloneTree: unitTree(),
  nameTemplate: "my_new_unit{variant}",
  useModdersPrefix: false,
  moddersPrefix: "",
  variantAxes: [],
  columnOverrides: [],
  generateLoc: false,
  autoFollowReferences: false,
  ...extra,
});

const rootFilter = (id: string, key = "emp_spearmen", column = "unit") =>
  node(id, "filter", { filters: [{ column, value: key, operator: "AND", not: false, matchMode: "full" }] });

const overrideOf = (table: string, column: string, value: string) => ({ table, column, value });

const shieldAxis = {
  id: "shield",
  values: [
    { id: "s1", suffix: "_shielded", overrides: [overrideOf("land_units_tables", "shield", "1")] },
    { id: "s2", suffix: "_unshielded", overrides: [overrideOf("land_units_tables", "shield", "0")] },
  ],
};
const qualityAxis = {
  id: "quality",
  values: [
    { id: "q1", suffix: "_elite", overrides: [overrideOf("unit_stats_land_tables", "attack", "x*2")] },
    { id: "q2", suffix: "_green", overrides: [overrideOf("unit_stats_land_tables", "attack", "x/2")] },
  ],
};
const rangeAxis = (extra: Record<string, unknown>) => ({ id: "range", kind: "range", values: [], ...extra });

export const deepCloneCases = async () => {
  const dataNodes = (ids: Array<[string, Record<string, unknown>]>) =>
    ids.map(([id, config]) => node(id, "deepclone", config));
  const clones: Array<[string, Record<string, unknown>]> = [
    ["closure", base()],
    ["caste", base({ cloneTree: unitTree({ cloneCaste: true }) })],
    ["variants", base({ nameTemplate: "unit{variant}", variantAxes: [shieldAxis, qualityAxis] })],
    ["self_original", base({ nameTemplate: "{selfOriginal}_copy", autoFollowReferences: false })],
    ["original_template", base({ nameTemplate: "{original}_x" })],
    ["prefix_once", base({ nameTemplate: "pj_unit", useModdersPrefix: true, moddersPrefix: "pj_" })],
    ["prefix_added", base({ nameTemplate: "unit", useModdersPrefix: true, moddersPrefix: "pj_" })],
    ["no_prefix_set", base({ useModdersPrefix: true, moddersPrefix: "" })],
    ["collision", base({ nameTemplate: "other_unit" })],
    ["follow", base({ autoFollowReferences: true })],
    ["follow_variants", base({ autoFollowReferences: true, nameTemplate: "u{variant}", variantAxes: [shieldAxis] })],
    ["follow_unchecked", base({ autoFollowReferences: true, cloneTree: unitTree({ reverseUnchecked: true }) })],
    [
      "follow_deep",
      base({
        autoFollowReferences: true,
        cloneTree: hop("land_units_tables", "key", "", "forward", true),
        nameTemplate: "land{variant}",
      }),
    ],
    [
      "overrides",
      base({
        columnOverrides: [
          overrideOf("main_units_tables", "cost", "x*2"),
          overrideOf("main_units_tables", "caste", "x"),
          overrideOf("unit_stats_land_tables", "attack", "x*1.5"),
          overrideOf("unit_stats_land_tables", "speed", "x/3"),
          overrideOf("land_units_tables", "shield", "5"),
          overrideOf("main_units_tables", "cost", "{{unresolved}}"),
          overrideOf("main_units_tables", "cost", "x +"),
          overrideOf("main_units_tables", "missing_column", "1"),
          overrideOf("not_in_plan_tables", "cost", "1"),
          overrideOf("main_units_tables", "cost", "{original}"),
        ],
      }),
    ],
    [
      "override_templates",
      base({
        columnOverrides: [
          overrideOf("land_units_tables", "shield", "{selfOriginal}-{original}-{variant}"),
          overrideOf("land_units_tables", "shield", ""),
        ],
        variantAxes: [shieldAxis],
        nameTemplate: "t{variant}",
      }),
    ],
    ["dollar_names", base({ nameTemplate: "a$&b$$c$'{variant}" })],
    [
      "range",
      base({
        nameTemplate: "n{variant}",
        variantAxes: [
          rangeAxis({
            rangeStart: "1",
            rangeEnd: "3",
            rangeOverrides: [overrideOf("main_units_tables", "cost", "{n}00")],
          }),
        ],
      }),
    ],
    [
      "range_steps",
      base({
        nameTemplate: "n{variant}",
        variantAxes: [rangeAxis({ rangeStart: "5", rangeEnd: "1", rangeStep: "-2", rangeSuffix: "_v{n}" })],
      }),
    ],
    ["range_default_start", base({ nameTemplate: "n{variant}", variantAxes: [rangeAxis({ rangeEnd: "2" })] })],
    [
      "range_empty_start",
      base({ nameTemplate: "n{variant}", variantAxes: [rangeAxis({ rangeStart: "", rangeEnd: "2", rangeStep: "" })] }),
    ],
    [
      "range_cannot_count",
      base({
        nameTemplate: "n{variant}",
        variantAxes: [
          rangeAxis({ rangeStart: "3", rangeEnd: "1" }),
          rangeAxis({ rangeEnd: "x" }),
          rangeAxis({ rangeEnd: "3", rangeStep: "0" }),
        ],
      }),
    ],
    ["range_times_list", base({ nameTemplate: "n{variant}", variantAxes: [shieldAxis, rangeAxis({ rangeEnd: "2" })] })],
    ["range_runaway", base({ nameTemplate: "n{variant}", variantAxes: [rangeAxis({ rangeEnd: "5000" })] })],
    [
      "variant_limit",
      base({ nameTemplate: "n{variant}", variantAxes: [rangeAxis({ rangeEnd: "50" }), rangeAxis({ rangeEnd: "50" })] }),
    ],
    ["template_without_variant", base({ nameTemplate: "same", variantAxes: [shieldAxis] })],
    [
      "node_template",
      base({
        cloneTree: hop("main_units_tables", "unit", "", "forward", true, [
          hop("land_units_tables", "key", "land_unit", "forward", true, [], {
            nameTemplate: "{selfOriginal}_L{variant}",
          }),
        ]),
      }),
    ],
    ["db_prefixed_root", base({ cloneTree: hop("db\\main_units_tables\\data__", "unit", "", "forward", true) })],
    [
      "numeric_ids",
      base({ autoFollowReferences: true, nameTemplate: "ids{variant}", variantAxes: [shieldAxis, qualityAxis] }),
    ],
  ];

  const errors: Array<[string, Record<string, unknown>]> = [
    ["no_tree", {}],
    ["empty_tree", { cloneTree: {} }],
    ["no_config_fields", { cloneTree: unitTree() }],
  ];

  const ids = clones.map(([id]) => id);
  return [
    await buildFixture({
      name: "deep-clone-core",
      description:
        "Deep Clone over the units of the deepClone tests: the selected closure and an unselected caste, a keyless reverse hop, two variant axes with formula overrides, {selfOriginal} and {original} templates, the modders prefix (once, added, missing), a collision, auto-follow (permissions, a composite-key junction, a numeric id, the ignored ownership junction, rows that would override the original), an unchecked reverse hop, a deeper root, override formulas (integer rounding, floats, plain numbers, an unresolved option, a bad formula, a missing column, a table outside the plan), template overrides, `$` in a key, range axes (counting from 1, descending, empty start, cannot count, times a list, runaway, the variant limit), a node template, a `db\\` root name, and the errors (no plan, an empty plan, no tables).",
      packs: { "units_mod.pack": deepCloneUnitEntries() },
      environment: { schemas: deepCloneSchemas(), moddersPrefix: "app_" },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "units_mod.pack" }),
            node("units", "tableselectiondropdown", { selectedTable: "main_units_tables" }),
            rootFilter("root"),
            rootFilter("nothing", "no_such_unit"),
            ...dataNodes(clones),
            ...dataNodes(errors),
            node("empty_input", "deepclone", base()),
            node("wrong_input", "deepclone", base()),
            saveNode("save_closure", "dc_closure"),
            saveNode("save_follow", "dc_follow"),
            saveNode("save_variants", "dc_variants"),
            saveNode("save_numeric", "dc_numeric"),
          ],
          [
            edge("packs", "units"),
            edge("units", "root"),
            edge("units", "nothing"),
            ...[...ids, ...errors.map(([id]) => id)].map((id) => edge("root", id)),
            edge("nothing", "empty_input"),
            edge("packs", "wrong_input"),
            edge("closure", "save_closure"),
            edge("follow", "save_follow"),
            edge("variants", "save_variants"),
            edge("numeric_ids", "save_numeric"),
          ],
        ),
      ],
      nodes: ["deepclone", "packedfiles", "tableselectiondropdown", "filter", "savechanges"],
      rules: ["E1"],
    }),
    ...(await deepCloneFileCases()),
    ...(await deepCloneLocCases()),
    ...(await deepClonePlanCases()),
  ];
};

const portholes = "ui\\units\\minspec_portholes\\";
const meshes = "variantmeshes\\variantmeshdefinitions\\";
const bytesOf = (...values: number[]) => Buffer.from(values);

/** Key-addressed art (`filename_relative_path`): file copies named after the new key, found in the input packs and the vanilla ones. */
const deepCloneFileCases = async () => {
  const mainRows = [
    "art_basic",
    "art_gap",
    "art_three",
    "art_mask_only",
    "art_none",
    "art_vanilla",
    "art_override",
    "Art_Upper",
  ].map((unit, index) => [unit, `${unit}_land`, "melee_infantry", 100 + index]);
  const variantRows = [
    ["xyxyxy", "", "xyxyxy"],
    ["wh_main_emp_greatswords", "", "emp_greatswords"],
    ["nofile", "", "nofile"],
    ["wild", "variantmeshes\\wh_variantmodels\\emp\\wild", ""],
    ["wild_missing", "variantmeshes\\wh_variantmodels\\emp\\absent", ""],
    ["wild_unrelated", "variantmeshes\\wh_variantmodels\\emp\\other", ""],
  ];
  const clone = (extra: Record<string, unknown> = {}) =>
    base({
      cloneTree: hop("main_units_tables", "unit", "", "forward", true),
      nameTemplate: "my_new_unit{variant}",
      ...extra,
    });
  const variantClone = (extra: Record<string, unknown> = {}) =>
    base({
      cloneTree: hop("variants_tables", "variant_name", "", "forward", true),
      nameTemplate: "{selfOriginal}_clone",
      ...extra,
    });
  const unitNodes: Array<[string, string, Record<string, unknown>]> = [
    ["porthole", "art_basic", clone()],
    ["masks_gap", "art_gap", clone()],
    ["masks_three", "art_three", clone()],
    ["mask_only", "art_mask_only", clone()],
    ["no_art", "art_none", clone()],
    ["vanilla_art", "art_vanilla", clone()],
    ["override_art", "art_override", clone()],
    ["upper_case", "Art_Upper", clone()],
    ["per_variant", "art_three", clone({ nameTemplate: "u{variant}", variantAxes: [shieldAxis] })],
    ["keeps_key", "art_basic", clone({ nameTemplate: "art_basic" })],
  ];
  const variantNodes: Array<[string, string, Record<string, unknown>]> = [
    ["mesh_definition", "xyxyxy", variantClone()],
    ["mesh_other_name", "wh_main_emp_greatswords", variantClone()],
    ["mesh_missing", "nofile", variantClone()],
    ["wildcard", "wild", variantClone()],
    ["wildcard_missing", "wild_missing", variantClone()],
    ["wildcard_unrelated", "wild_unrelated", variantClone()],
  ];
  return [
    await buildFixture({
      name: "deep-clone-files",
      description:
        "Deep Clone copying key-addressed art: a porthole and its masks (a gap ends the numbered masks, a mask without a porthole, three masks past the two the schema lists), a unit with no art, art that only a vanilla pack holds, art a mod overrides, an upper-case key (the vanilla index is lower case), a copy per variant, a row that keeps its key, variant mesh definitions (a file named after another column, none present) and wildcard folders (several files, a missing folder, a folder not holding the key). The copies are saved verbatim by Save Changes under their new names.",
      packs: {
        "art_mod.pack": [
          dbEntry(schemaOfTable("main_units_tables"), "main_units_tables", "data__", mainRows),
          dbEntry(schemaOfTable("variants_tables"), "variants_tables", "data__", variantRows),
          textEntry(`${portholes}art_basic.png`, bytesOf(1, 1)),
          textEntry(`${portholes}art_gap.png`, bytesOf(2, 0)),
          textEntry(`${portholes}art_gap_mask1.png`, bytesOf(2, 1)),
          textEntry(`${portholes}art_gap_mask2.png`, bytesOf(2, 2)),
          textEntry(`${portholes}art_gap_mask4.png`, bytesOf(2, 4)),
          textEntry(`${portholes}art_three.png`, bytesOf(3, 0)),
          textEntry(`${portholes}art_three_mask1.png`, bytesOf(3, 1)),
          textEntry(`${portholes}art_three_mask2.png`, bytesOf(3, 2)),
          textEntry(`${portholes}art_three_mask3.png`, bytesOf(3, 3)),
          textEntry(`${portholes}art_mask_only_mask1.png`, bytesOf(4, 1)),
          textEntry(`${portholes}art_override.png`, bytesOf(5, 5)),
          textEntry(`${portholes}Art_Upper.png`, bytesOf(6, 6)),
          textEntry(`${meshes}xyxyxy.variantmeshdefinition`, "xyxyxy definition"),
          textEntry(`${meshes}emp_greatswords.variantmeshdefinition`, "greatswords definition"),
          textEntry("variantmeshes\\wh_variantmodels\\emp\\wild\\body.rigid_model_v2", "body"),
          textEntry("variantmeshes\\wh_variantmodels\\emp\\wild\\head.rigid_model_v2", "head"),
          textEntry("variantmeshes\\wh_variantmodels\\emp\\other\\arm.rigid_model_v2", "arm"),
        ],
      },
      dataPacks: {
        "db.pack": [
          textEntry(`${portholes}art_vanilla.png`, bytesOf(7, 7)),
          textEntry(`${portholes}art_vanilla_mask1.png`, bytesOf(7, 8)),
          textEntry(`${portholes}art_override.png`, bytesOf(8, 8)),
          textEntry(`${portholes}art_upper.png`, bytesOf(9, 9)),
          textEntry("variantmeshes\\wh_variantmodels\\emp\\absent\\vanilla_part.rigid_model_v2", "absent part"),
        ],
      },
      environment: { schemas: deepCloneSchemas(), vanillaPackNames: ["db.pack"], moddersPrefix: "app_" },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "art_mod.pack" }),
            node("units", "tableselectiondropdown", { selectedTable: "main_units_tables" }),
            node("variants", "tableselectiondropdown", { selectedTable: "variants_tables" }),
            ...unitNodes.flatMap(([id, key, config]) => [rootFilter(`root_${id}`, key), node(id, "deepclone", config)]),
            ...variantNodes.flatMap(([id, key, config]) => [
              rootFilter(`root_${id}`, key, "variant_name"),
              node(id, "deepclone", config),
            ]),
            saveNode("save_porthole", "art_porthole"),
            saveNode("save_masks", "art_masks"),
            saveNode("save_vanilla", "art_vanilla_out"),
            saveNode("save_variants", "art_variants"),
            saveNode("save_wildcard", "art_wildcard"),
          ],
          [
            edge("packs", "units"),
            edge("packs", "variants"),
            ...unitNodes.flatMap(([id]) => [edge("units", `root_${id}`), edge(`root_${id}`, id)]),
            ...variantNodes.flatMap(([id]) => [edge("variants", `root_${id}`), edge(`root_${id}`, id)]),
            edge("porthole", "save_porthole"),
            edge("masks_three", "save_masks"),
            edge("override_art", "save_vanilla"),
            edge("mesh_other_name", "save_variants"),
            edge("wildcard", "save_wildcard"),
          ],
        ),
      ],
      nodes: ["deepclone", "packedfiles", "tableselectiondropdown", "filter", "savechanges"],
      rules: ["E1"],
    }),
  ];
};

const withLocFields = (schemas: Record<string, DBVersion[]>, tables: Record<string, Partial<DBVersion>>) => {
  const copy = JSON.parse(JSON.stringify(schemas)) as Record<string, DBVersion[]>;
  for (const [table, extra] of Object.entries(tables)) Object.assign(copy[table][0], extra);
  return copy;
};

/** The loc text Deep Clone copies for generated rows, and the loc files that a partial read taints. */
const deepCloneLocCases = async () => {
  const locNames = (key: string) => [`main_units_onscreen_name_${key}`, `land_units_onscreen_name_${key}`];
  const schemas = withLocFields(deepCloneSchemas(), {
    land_units_tables: { localised_fields: [locField] } as Partial<DBVersion>,
    unit_castes_tables: { localised_fields: [locField, { ...locField, name: "tooltip_text" }] } as Partial<DBVersion>,
    unit_stats_land_tables: { localised_fields: [locField], localised_key_order: [] } as Partial<DBVersion>,
    units_to_groupings_tables: { localised_fields: [locField] } as Partial<DBVersion>,
  });
  const clone = (extra: Record<string, unknown> = {}) =>
    base({ cloneTree: unitTree({ cloneCaste: true }), generateLoc: true, autoFollowReferences: true, ...extra });
  const truncated = locBytes([
    ["main_units_onscreen_name_emp_spearmen", "cut"],
    ["second", "never read"],
  ]).subarray(0, 14 + 16);
  const badMarker = Buffer.from(locBytes([["a", "b"]]));
  badMarker[0] = 0x00;
  return [
    await buildFixture({
      name: "deep-clone-localization",
      description:
        "Deep Clone with generateLoc: the English text of the original key from the vanilla locale pack (it wins over a mod's text for the same key, a blank text is skipped for the next source), a key only a mod has, a key nobody has (an empty text), keys built from the schema's localised_key_order, from the single referenced column and from the first key column, tables without localised fields or key, text of a loc file that is cut off or has a bad marker (a partial read taints the result), generateLoc off, and the generated file saved as `text\\db\\<pack>_<suffix>.loc`.",
      packs: {
        "units_mod.pack": [
          ...deepCloneUnitEntries(),
          textEntry(
            "text\\db\\units_mod.loc",
            locBytes([
              ["main_units_onscreen_name_emp_spearmen", "Mod spearmen"],
              ["land_units_onscreen_name_emp_spearmen_land", "Mod land"],
              ["unit_castes_onscreen_name_melee_infantry", "Mod caste"],
            ]),
          ),
        ],
        "cut_mod.pack": [...deepCloneUnitEntries(), textEntry("text\\db\\cut.loc", truncated)],
        "bad_mod.pack": [...deepCloneUnitEntries(), textEntry("text\\db\\bad.loc", badMarker)],
      },
      dataPacks: {
        "local_en.pack": [
          textEntry(
            "text\\db\\vanilla.loc",
            locBytes([
              ["main_units_onscreen_name_emp_spearmen", "Vanilla spearmen"],
              ["land_units_onscreen_name_emp_spearmen_land", ""],
              ["unit_stats_land_onscreen_name_emp_spearmen_stats", "Vanilla stats"],
              ["unit_castes_tooltip_text_melee_infantry", "Vanilla caste tooltip"],
              ["", "no key"],
            ]),
          ),
        ],
      },
      environment: { schemas, moddersPrefix: "app_" },
      runs: [
        run(
          [
            node("units_pack", "packedfiles", { textValue: "units_mod.pack" }),
            node("cut_pack", "packedfiles", { textValue: "cut_mod.pack" }),
            node("bad_pack", "packedfiles", { textValue: "bad_mod.pack" }),
            node("units", "tableselectiondropdown", { selectedTable: "main_units_tables" }),
            node("cut_units", "tableselectiondropdown", { selectedTable: "main_units_tables" }),
            node("bad_units", "tableselectiondropdown", { selectedTable: "main_units_tables" }),
            rootFilter("root"),
            rootFilter("cut_root"),
            rootFilter("bad_root"),
            node("with_loc", "deepclone", clone()),
            node("variants_loc", "deepclone", clone({ nameTemplate: "u{variant}", variantAxes: [shieldAxis] })),
            node("without_loc", "deepclone", clone({ generateLoc: false })),
            node("cut_loc", "deepclone", clone()),
            node("bad_loc", "deepclone", clone()),
            saveNode("save_loc", "dc_loc"),
            saveNode("save_cut", "dc_loc_cut"),
          ],
          [
            edge("units_pack", "units"),
            edge("cut_pack", "cut_units"),
            edge("bad_pack", "bad_units"),
            edge("units", "root"),
            edge("cut_units", "cut_root"),
            edge("bad_units", "bad_root"),
            edge("root", "with_loc"),
            edge("root", "variants_loc"),
            edge("root", "without_loc"),
            edge("cut_root", "cut_loc"),
            edge("bad_root", "bad_loc"),
            edge("with_loc", "save_loc"),
            edge("cut_loc", "save_cut"),
          ],
        ),
      ],
      nodes: ["deepclone", "packedfiles", "tableselectiondropdown", "filter", "savechanges"],
      rules: ["E1"],
    }),
  ];
};

/** Which tables the plan reads (a partial table taints a result only when the node read it) and the errors that need another environment. */
const deepClonePlanCases = async () => {
  const entries = deepCloneUnitEntries().map((entry) => entry);
  const partial = (table: string, rows: unknown[][], declared: number) =>
    dbEntry(schemaOfTable(table), table, "data__", rows, declared);
  const partialEntries = [
    ...entries.filter((entry) => !/unit_permissions_tables|main_unit_ownership|unit_castes_tables/.test(entry.name)),
    partial(
      "unit_permissions_tables",
      [
        ["emp_spearmen", "emp_empire"],
        ["other_unit", "emp_empire"],
      ],
      5,
    ),
    partial("main_unit_ownership_content_pack_junctions_tables", [["emp_spearmen", "base_game"]], 4),
    partial("unit_castes_tables", [["melee_infantry", "Melee Infantry"]], 3),
  ];
  const nodes: Array<[string, Record<string, unknown>]> = [
    ["follow_off", base({ autoFollowReferences: false })],
    ["follow_on", base({ autoFollowReferences: true })],
    ["caste_unselected", base({ autoFollowReferences: true, cloneTree: unitTree() })],
    ["caste_selected", base({ autoFollowReferences: true, cloneTree: unitTree({ cloneCaste: true }) })],
    ["keyless_root_hop", base({ autoFollowReferences: true, cloneTree: unitTree({ reverseUnchecked: true }) })],
  ];
  return [
    await buildFixture({
      name: "deep-clone-plan",
      description:
        "Which tables Deep Clone reads: a partial table taints the result only when the plan reaches it (reverse references of a renamed key with auto-follow on, a selected hop), never when auto-follow is off, the hop is unchecked, or the table is an ignored ownership junction; and the save of a tainted result is refused as a partial save.",
      packs: { "partial_mod.pack": partialEntries },
      environment: { schemas: deepCloneSchemas(), moddersPrefix: "app_" },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "partial_mod.pack" }),
            node("units", "tableselectiondropdown", { selectedTable: "main_units_tables" }),
            rootFilter("root"),
            ...nodes.map(([id, config]) => node(id, "deepclone", config)),
            saveNode("save_tainted", "dc_tainted"),
            saveNode("save_clean", "dc_clean"),
          ],
          [
            edge("packs", "units"),
            edge("units", "root"),
            ...nodes.map(([id]) => edge("root", id)),
            edge("follow_on", "save_tainted"),
            edge("follow_off", "save_clean"),
          ],
        ),
      ],
      nodes: ["deepclone", "packedfiles", "tableselectiondropdown", "filter", "savechanges"],
      rules: ["E1"],
    }),
    await buildFixture({
      name: "deep-clone-no-prefix",
      description:
        "Deep Clone with a modders prefix asked for and none saved with the flow or in the app: it fails instead of writing keys without the prefix; the same plan without the prefix runs; a root table without a schema is skipped.",
      packs: { "units_mod.pack": deepCloneUnitEntries() },
      environment: { schemas: deepCloneSchemas(), moddersPrefix: "" },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "units_mod.pack" }),
            node("units", "tableselectiondropdown", { selectedTable: "main_units_tables" }),
            rootFilter("root"),
            node("needs_prefix", "deepclone", base({ useModdersPrefix: true, moddersPrefix: "" })),
            node("blank_prefix", "deepclone", base({ useModdersPrefix: true, moddersPrefix: "   " })),
            node("no_prefix", "deepclone", base({ useModdersPrefix: false })),
            node("default_use", "deepclone", { ...base(), useModdersPrefix: undefined }),
          ],
          [
            edge("packs", "units"),
            edge("units", "root"),
            edge("root", "needs_prefix"),
            edge("root", "blank_prefix"),
            edge("root", "no_prefix"),
            edge("root", "default_use"),
          ],
        ),
      ],
      nodes: ["deepclone", "packedfiles", "tableselectiondropdown", "filter"],
      rules: ["E1"],
    }),
  ];
};
