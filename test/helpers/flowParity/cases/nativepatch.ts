import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";

import { run, standardSchemas } from "./data";
import { buildFixture, col, dbEntry, edge, node, saveNode, schemaOf, textEntry } from "./lib";

type Json = Record<string, any>;

const docsTemplate = (): Json =>
  JSON.parse(
    readFileSync(
      path.resolve(process.cwd(), "docs", "examples", "native-patch-flow", "data-only.wh3patchtemplate.json"),
      "utf8",
    ),
  );

const at = (offset: number) => ({ block: "mapping_storage", offset });

/** The documented data-only template, changed by `change` (the manifest and its identity stay in step). */
const template = (id: string, change: (value: Json) => void = () => undefined): Json => {
  const value = docsTemplate();
  value.template.id = id;
  value.native_patch.package.id = id;
  change(value);
  return value;
};

const tableParameter = (columns: Json[], capacity = 8, offset = 0) => ({
  id: "data",
  type: "table",
  capacity,
  columns,
  count_at: at(offset),
  entries_at: at(offset + 4),
});

const typedTemplate = (id: string, column: Json) =>
  template(id, (value) => {
    value.native_patch.blocks[0].size = 4096;
    value.native_patch.parameters = [tableParameter([{ name: "key", type: "ascii", max_bytes: 15 }, column], 4)];
    value.inputs.tables = [
      {
        id: "typed",
        table_name: "Typed",
        parameter: "data",
        max_rows: 4,
        group_by: "key",
        value_column: column.name,
        provider_merge: "identical_by_group",
      },
    ];
  });

const sha = (bytes: Buffer | string) => createHash("sha256").update(bytes).digest("hex");

const PAYLOAD = Buffer.from([1, 2, 3, 4, 5, 6, 7, 8]);
const OTHER_PAYLOAD = Buffer.from([9, 9, 9]);

const richScalars = (value: Json) => {
  const parameters = value.native_patch.parameters;
  value.native_patch.blocks[0].size = 4096;
  parameters.push(
    { id: "enabled", type: "bool", default: true, at: at(300) },
    { id: "amount", type: "u32", default: 5, min: 0, max: 10, at: at(304) },
    { id: "delta", type: "i32", default: -2, min: -5, max: 5, at: at(308) },
    { id: "ratio", type: "f32", default: 0.5, min: 0, max: 2, at: at(312) },
    {
      id: "keys",
      type: "ascii_key_list",
      default: ["alpha", "beta", "alpha"],
      capacity: 4,
      max_key_bytes: 8,
      count_at: at(316),
      entries_at: at(320),
    },
  );
  value.inputs.scalars = ["enabled", "amount", "delta", "ratio", "keys"].map((id) => ({ id, parameter: id }));
};

const v2Template = (id: string) =>
  template(id, (value) => {
    const manifest = value.native_patch;
    manifest.format_version = 2;
    manifest.requires_loader.capabilities = ["blocks.v1", "signatures.v2"];
    manifest.parameters = [];
    manifest.signatures = [
      { id: "sig", module: "game", pattern: "48 8B ?? 05", scope: "readable" },
      { id: "sig2", module: "game", pattern: "90 90" },
    ];
    manifest.symbols = {
      entry: { signature: "sig", offset: 4 },
      "10": { module: "game", rva: "0x00ABC" },
      "2": { block: "mapping_storage", offset: 8 },
    };
    manifest.guards = [{ id: "g", at: { symbol: "entry" }, expected: "4889" }];
    manifest.writes = [
      {
        id: "w",
        at: {
          relative: {
            from: { module: "game", rva: "0x1000" },
            kind: "rel32",
            operand_offset: 1,
            instruction_end_offset: 5,
          },
        },
        expected: "E800000000",
        bytes: "9090909090",
      },
    ];
    manifest.fixups = [
      { kind: "abs64", at: { block: "mapping_storage", offset: 0 }, target: { symbol: "entry" }, addend: 0 },
    ];
    manifest.runtime_functions = [];
    manifest.assets = [
      { id: "asset", virtual_path: "ui/x.png", sha256: "A".repeat(64), type: "pack_entry", required: true },
    ];
    manifest.on_failure = "warn";
    value.inputs = { scalars: [], tables: [] };
  });

const v1Template = (id: string) =>
  template(id, (value) => {
    const manifest = value.native_patch;
    manifest.format_version = 1;
    manifest.requires_loader.capabilities = ["blocks.v1"];
    manifest.target.sha256 = "B".repeat(64);
    delete manifest.signatures;
    manifest.parameters = [{ id: "enabled", type: "bool", default: false, at: at(0) }];
    manifest.blocks[0].source = { hex: "00ff" };
    manifest.blocks[0].size = 2;
    value.inputs = { scalars: [{ id: "enabled", parameter: "enabled" }], tables: [] };
  });

const payloadTemplate = (id: string, blocks: Json[]) =>
  template(id, (value) => {
    value.native_patch.blocks = blocks;
  });

const file = (name: string, bytes: Buffer, extra: Json = {}) => ({ file: name, sha256: extra.sha256 ?? sha(bytes) });

/** Mutations of the documented manifest that must be refused, with the error each one gets. */
const refusals: Array<[string, (value: Json) => void] | [string, string]> = [
  [
    "extra_field",
    (value) => {
      value.native_patch.surprise = 1;
    },
  ],
  [
    "bad_block_id",
    (value) => {
      value.native_patch.blocks[0].id = "bad id";
    },
  ],
  [
    "bad_source",
    (value) => {
      value.native_patch.blocks[0].source = { zero: true, hex: "00" };
    },
  ],
  [
    "bad_protection",
    (value) => {
      value.native_patch.blocks[0].protection = "x";
    },
  ],
  [
    "block_size_zero",
    (value) => {
      value.native_patch.blocks[0].size = 0;
    },
  ],
  [
    "bad_symbol_name",
    (value) => {
      value.native_patch.symbols = { "bad name": { module: "game", rva: "0x10" } };
    },
  ],
  [
    "bad_semver",
    (value) => {
      value.native_patch.package.version = "1.0";
      value.template.version = "1.0";
    },
  ],
  [
    "loader_too_new",
    (value) => {
      value.native_patch.requires_loader.min_version = "9.0.0";
    },
  ],
  [
    "unknown_capability",
    (value) => {
      value.native_patch.requires_loader.capabilities.push("nope.v1");
    },
  ],
  [
    "missing_table_capability",
    (value) => {
      value.native_patch.requires_loader.capabilities = ["blocks.v1"];
    },
  ],
  [
    "identity_mismatch",
    (value) => {
      value.template.version = "2.0.0";
    },
  ],
  [
    "bad_rva",
    (value) => {
      value.native_patch.allocation_policy.max_rva_exclusive = "0x70000000";
    },
  ],
  [
    "bad_format",
    (value) => {
      value.format_version = 2;
    },
  ],
  [
    "extra_root",
    (value) => {
      value.extra = true;
    },
  ],
  [
    "merge_policy",
    (value) => {
      value.inputs.tables[0].provider_merge = "last";
    },
  ],
  [
    "missing_parameter",
    (value) => {
      value.inputs.tables[0].parameter = "ghost";
    },
  ],
  [
    "three_columns",
    (value) => {
      value.native_patch.parameters[0].columns.push({ name: "third", type: "bool" });
    },
  ],
  [
    "rows_over_capacity",
    (value) => {
      value.inputs.tables[0].max_rows = 9;
    },
  ],
  [
    "duplicate_input",
    (value) => {
      value.inputs.scalars = [{ id: "mappings", parameter: "x" }];
    },
  ],
  [
    "guard_in_block",
    (value) => {
      value.native_patch.guards = [{ id: "g", at: { block: "mapping_storage", offset: 0 }, expected: "00" }];
    },
  ],
  [
    "symbol_cycle",
    (value) => {
      value.native_patch.format_version = 2;
      value.native_patch.signatures = [];
      value.native_patch.symbols = { a: { symbol: "b" }, b: { symbol: "a" } };
      value.native_patch.guards = [{ id: "g", at: { symbol: "a" }, expected: "00" }];
    },
  ],
  [
    "v1_with_signatures",
    (value) => {
      value.native_patch.format_version = 1;
      value.native_patch.target.sha256 = "c".repeat(64);
      value.native_patch.parameters = [];
      value.inputs = { scalars: [], tables: [] };
    },
  ],
  [
    "name_not_text",
    (value) => {
      value.template.name = "";
    },
  ],
  [
    "capability_twice",
    (value) => {
      value.native_patch.requires_loader.capabilities = ["blocks.v1", "blocks.v1", "table-parameters.v1"];
    },
  ],
  [
    "no_signatures_key",
    (value) => {
      delete value.native_patch.signatures;
    },
  ],
  [
    "parameter_kind",
    (value) => {
      value.native_patch.parameters.push({ id: "x", type: "text", default: "a" });
    },
  ],
  [
    "parameter_bool_default",
    (value) => {
      value.native_patch.parameters.push({ id: "x", type: "bool", default: 1, at: at(0) });
    },
  ],
  [
    "parameter_range_order",
    (value) => {
      value.native_patch.parameters.push({ id: "x", type: "u32", default: 9, min: 0, max: 5, at: at(0) });
    },
  ],
  [
    "parameter_negative_u32",
    (value) => {
      value.native_patch.parameters.push({ id: "x", type: "u32", default: 0, min: -1, max: 5, at: at(0) });
    },
  ],
  [
    "column_kind",
    (value) => {
      value.native_patch.parameters[0].columns[0].type = "text";
    },
  ],
  [
    "column_empty",
    (value) => {
      value.native_patch.parameters[0].columns = [];
    },
  ],
  [
    "duplicate_column",
    (value) => {
      value.native_patch.parameters[0].columns[1].name = "flag";
    },
  ],
  [
    "table_too_big",
    (value) => {
      value.native_patch.parameters[0].capacity = 100000;
      value.native_patch.parameters[0].columns[0].max_bytes = 4096;
      value.inputs.tables[0].max_rows = 100000;
    },
  ],
  [
    "fixup_kind",
    (value) => {
      value.native_patch.fixups = [{ kind: "abs32", at: at(0), target: { module: "game", rva: "0x10" }, addend: 0 }];
    },
  ],
  [
    "fixup_location",
    (value) => {
      value.native_patch.fixups = [
        { kind: "abs64", at: { symbol: "x" }, target: { module: "game", rva: "0x10" }, addend: 0 },
      ];
    },
  ],
  [
    "fixup_relative",
    (value) => {
      value.native_patch.fixups = [{ kind: "rel32", at: at(0), target: { module: "game", rva: "0x10" }, addend: 0 }];
    },
  ],
  [
    "write_lengths",
    (value) => {
      value.native_patch.writes = [{ id: "w", at: { module: "game", rva: "0x10" }, expected: "00", bytes: "0000" }];
    },
  ],
  [
    "write_odd_hex",
    (value) => {
      value.native_patch.writes = [{ id: "w", at: { module: "game", rva: "0x10" }, expected: "0", bytes: "0" }];
    },
  ],
  [
    "block_hash",
    (value) => {
      value.native_patch.blocks[0].source = { file: "a.bin", sha256: "zz" };
    },
  ],
  [
    "block_path_up",
    (value) => {
      value.native_patch.blocks[0].source = { file: "../a.bin", sha256: "a".repeat(64) };
    },
  ],
  [
    "block_base64",
    (value) => {
      value.native_patch.blocks[0].source = { base64: "!!", sha256: "a".repeat(64) };
    },
  ],
  [
    "block_alignment",
    (value) => {
      value.native_patch.blocks[0].alignment = 3;
    },
  ],
  [
    "block_twice",
    (value) => {
      value.native_patch.blocks.push({ ...value.native_patch.blocks[0] });
    },
  ],
  [
    "requires_item",
    (value) => {
      value.native_patch.requires = [{ id: "dep" }];
    },
  ],
  [
    "requires_semver",
    (value) => {
      value.native_patch.requires = [{ id: "dep", version: "x" }];
    },
  ],
  [
    "claim_twice",
    (value) => {
      value.native_patch.claims = [
        { domain: "d", key: "k" },
        { domain: "d", key: "k" },
      ];
    },
  ],
  [
    "conflicts_twice",
    (value) => {
      value.native_patch.conflicts = ["a", "a"];
    },
  ],
  [
    "target_name",
    (value) => {
      value.native_patch.target.filename = "Other.exe";
    },
  ],
  [
    "lifecycle",
    (value) => {
      value.native_patch.lifecycle.apply = "later";
    },
  ],
  [
    "allocation_type",
    (value) => {
      value.native_patch.allocation_policy.type = "heap";
    },
  ],
  [
    "asset_hash",
    (value) => {
      value.native_patch.assets = [{ id: "a", virtual_path: "x.png", sha256: "1", type: "pack_entry", required: true }];
    },
  ],
  [
    "asset_optional",
    (value) => {
      value.native_patch.assets = [
        { id: "a", virtual_path: "x.png", sha256: "a".repeat(64), type: "pack_entry", required: false },
      ];
    },
  ],
  [
    "on_failure",
    (value) => {
      value.native_patch.on_failure = "explode";
    },
  ],
  [
    "on_failure_number",
    (value) => {
      value.native_patch.on_failure = 5;
    },
  ],
  [
    "validation_text",
    (value) => {
      value.native_patch.validation = { offline_behavior: 5 };
    },
  ],
  [
    "signature_pattern",
    (value) => {
      value.native_patch.format_version = 2;
      value.native_patch.requires_loader.capabilities.push("signatures.v2");
      value.native_patch.parameters = [];
      value.native_patch.signatures = [{ id: "s", module: "game", pattern: "4G", scope: "executable" }];
      value.inputs = { scalars: [], tables: [] };
    },
  ],
  [
    "signature_wildcards",
    (value) => {
      value.native_patch.format_version = 2;
      value.native_patch.requires_loader.capabilities.push("signatures.v2");
      value.native_patch.parameters = [];
      value.native_patch.signatures = [{ id: "s", module: "game", pattern: "?? ??" }];
      value.inputs = { scalars: [], tables: [] };
    },
  ],
  [
    "signature_without_capability",
    (value) => {
      value.native_patch.format_version = 2;
      value.native_patch.parameters = [];
      value.native_patch.signatures = [{ id: "s", module: "game", pattern: "90" }];
      value.inputs = { scalars: [], tables: [] };
    },
  ],
  [
    "table_in_v2",
    (value) => {
      value.native_patch.format_version = 2;
      value.native_patch.signatures = [];
    },
  ],
  [
    "symbols_array",
    (value) => {
      value.native_patch.symbols = [];
    },
  ],
];

export const nativePatchHazardCases = async () => {
  const templates: Record<string, Buffer> = {};
  const add = (name: string, value: Json | string | Buffer) => {
    templates[name] = Buffer.isBuffer(value)
      ? value
      : Buffer.from(typeof value === "string" ? value : JSON.stringify(value), "utf8");
  };
  add("base", template("hazard.base"));
  add("rich", template("hazard.rich", richScalars));
  add("v2", v2Template("hazard.v2"));
  add("v1", v1Template("hazard.v1"));
  add("bom", Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from(JSON.stringify(template("hazard.bom")))]));
  add("typed_u32", typedTemplate("hazard.u32", { name: "count", type: "u32" }));
  add("typed_i32", typedTemplate("hazard.i32", { name: "count", type: "i32" }));
  add("typed_f32", typedTemplate("hazard.f32", { name: "count", type: "f32" }));
  add("typed_bool", typedTemplate("hazard.bool", { name: "count", type: "bool" }));
  add(
    "payloads",
    payloadTemplate("hazard.payloads", [
      { id: "one", size: PAYLOAD.length, alignment: 4, protection: "r", source: file("payload_one.bin", PAYLOAD) },
      { id: "again", size: PAYLOAD.length, alignment: 4, protection: "r", source: file("PAYLOAD_ONE.bin", PAYLOAD) },
      {
        id: "b64",
        size: 3,
        alignment: 1,
        protection: "r",
        source: { base64: Buffer.from([1, 2, 3]).toString("base64"), sha256: sha(Buffer.from([1, 2, 3])) },
      },
      { id: "zero", size: 16, alignment: 8, protection: "rw", source: { zero: true } },
    ]),
  );
  add(
    "payload_conflict",
    payloadTemplate("hazard.conflict", [
      { id: "one", size: PAYLOAD.length, alignment: 4, protection: "r", source: file("payload_one.bin", PAYLOAD) },
      {
        id: "two",
        size: PAYLOAD.length,
        alignment: 4,
        protection: "r",
        source: { file: "payload_one.bin", sha256: "d".repeat(64) },
      },
    ]),
  );
  add(
    "payload_missing",
    payloadTemplate("hazard.missing", [
      { id: "one", size: 3, alignment: 4, protection: "r", source: { file: "nowhere.bin", sha256: "e".repeat(64) } },
    ]),
  );
  add(
    "payload_wrong_hash",
    payloadTemplate("hazard.wronghash", [
      {
        id: "one",
        size: OTHER_PAYLOAD.length,
        alignment: 4,
        protection: "r",
        source: { file: "payload_other.bin", sha256: "f".repeat(64) },
      },
    ]),
  );
  add(
    "payload_wrong_size",
    payloadTemplate("hazard.wrongsize", [
      { id: "one", size: 5, alignment: 4, protection: "r", source: file("payload_other.bin", OTHER_PAYLOAD) },
    ]),
  );
  add("dup_key", '{"format":"x","format":"y"}');
  add("syntax", '{"format": "wh3-native-patch-template",}');
  add("not_object", "[1,2]");
  add("trailing", "{} garbage");
  add("bad_utf8", Buffer.from([0x7b, 0xff, 0x7d]));
  for (const [name, change] of refusals)
    add(`bad_${name}`, template(`hazard.bad.${name}`, change as (value: Json) => void));
  // v1 with signatures present: the schema refuses the key.
  add(
    "bad_v1_with_signatures",
    template("hazard.bad.v1sig", (value) => {
      value.native_patch.format_version = 1;
      value.native_patch.target.sha256 = "c".repeat(64);
      value.native_patch.parameters = [];
      value.inputs = { scalars: [], tables: [] };
    }),
  );

  const templateEntries = Object.entries(templates).map(([name, buffer]) =>
    textEntry(`whmm_patch_templates\\${name}.wh3patchtemplate.json`, buffer),
  );
  const packEntries = [
    ...templateEntries,
    textEntry("whmm_patch_templates\\payload_one.bin", PAYLOAD),
    textEntry("whmm_patch_templates\\payload_other.bin", OTHER_PAYLOAD),
    textEntry("whmm_patch_templates\\dup.wh3patchtemplate.json", "{}"),
    textEntry("whmm_patch_templates\\DUP.wh3patchtemplate.json", "{}"),
    textEntry("elsewhere\\x.wh3patchtemplate.json", "{}"),
  ];

  const names = Object.keys(templates);
  const rows = (id: string, rowsValue: Array<Record<string, string>>, columns: string[]) => [
    node(`${id}_schema`, "customschema", {}),
    node(id, "customrowsinput", {}),
    {
      configs: {
        [`${id}_schema`]: { schemaColumns: columns.map((name) => ({ name, type: "StringU8" })) },
        [id]: { tableName: `${id}_table`, customRows: rowsValue },
      },
      edge: edge(`${id}_schema`, id, "output", "input"),
    },
  ];
  const configs: Record<string, unknown> = {};
  const nodes: ReturnType<typeof node>[] = [];
  const edges: ReturnType<typeof edge>[] = [];
  const addRows = (id: string, rowsValue: Array<Record<string, string>>, columns: string[]) => {
    const [schemaNode, rowsNode, extra] = rows(id, rowsValue, columns) as [
      ReturnType<typeof node>,
      ReturnType<typeof node>,
      { configs: Record<string, unknown>; edge: ReturnType<typeof edge> },
    ];
    nodes.push(schemaNode, rowsNode);
    Object.assign(configs, extra.configs);
    edges.push(extra.edge);
  };
  const addPatch = (id: string, from: string | undefined, handle: string, config: Json) => {
    nodes.push(node(id, "nativepatch", {}));
    configs[id] = {
      selectedPackName: "",
      scalarValues: {},
      scalarOptionBindings: {},
      tableBindings: [handle],
      ...config,
    };
    if (from) edges.push(edge(from, id, "output", `input-table:${handle}`));
  };
  const saves: string[] = [];
  const addSave = (patch: string) => {
    const id = `save_${patch}`;
    nodes.push(saveNode(id, `np_${patch}`));
    edges.push(edge(patch, id));
    saves.push(id);
  };

  addRows(
    "rows",
    [
      { flag: "alpha", unit_set: "set_a" },
      { flag: "alpha", unit_set: "set_b" },
      { flag: "beta", unit_set: "set_c" },
      { flag: "alpha", unit_set: "set_a" },
    ],
    ["flag", "unit_set"],
  );
  addRows("rows_long_key", [{ flag: "a".repeat(16), unit_set: "x" }], ["flag", "unit_set"]);
  addRows("rows_bad_char", [{ flag: "a b", unit_set: "x" }], ["flag", "unit_set"]);
  addRows(
    "rows_nine",
    Array.from({ length: 9 }, (_, index) => ({ flag: `f${index}`, unit_set: "x" })),
    ["flag", "unit_set"],
  );
  addRows("rows_missing_column", [{ flag: "a" }], ["flag"]);
  addRows("rows_empty", [], ["flag", "unit_set"]);

  for (const name of names) {
    const handle = name.startsWith("typed_") ? "typed" : "mappings";
    if (name.startsWith("typed_")) continue;
    addPatch(`p_${name}`, ["v1", "v2"].includes(name) ? undefined : "rows", handle, {
      templatePath: `whmm_patch_templates/${name}.wh3patchtemplate.json`,
    });
  }
  for (const name of ["base", "rich", "v2", "v1", "bom", "payloads"]) addSave(`p_${name}`);

  // Scalars: a value outside its range, the wrong type, an unknown id, an unlisted key list entry.
  const rich = "whmm_patch_templates/rich.wh3patchtemplate.json";
  addPatch("p_scalars", "rows", "mappings", {
    templatePath: rich,
    scalarValues: { enabled: false, amount: 10, delta: -5, ratio: 2, keys: ["x", "x", "y"] },
  });
  addSave("p_scalars");
  addPatch("p_scalar_range", "rows", "mappings", { templatePath: rich, scalarValues: { amount: 11 } });
  addPatch("p_scalar_type", "rows", "mappings", { templatePath: rich, scalarValues: { enabled: "yes" } });
  addPatch("p_scalar_fraction", "rows", "mappings", { templatePath: rich, scalarValues: { amount: 1.5 } });
  addPatch("p_scalar_f32", "rows", "mappings", { templatePath: rich, scalarValues: { ratio: 3 } });
  addPatch("p_scalar_unknown", "rows", "mappings", { templatePath: rich, scalarValues: { nope: 1 } });
  addPatch("p_scalar_keys", "rows", "mappings", { templatePath: rich, scalarValues: { keys: ["bad key"] } });
  addPatch("p_scalar_capacity", "rows", "mappings", {
    templatePath: rich,
    scalarValues: { keys: ["a", "b", "c", "d", "e"] },
  });
  addPatch("p_scalar_width", "rows", "mappings", { templatePath: rich, scalarValues: { keys: ["abcdefghi"] } });

  // Rows: values the template cannot take.
  const base = "whmm_patch_templates/base.wh3patchtemplate.json";
  addPatch("p_long_key", "rows_long_key", "mappings", { templatePath: base });
  addPatch("p_bad_char", "rows_bad_char", "mappings", { templatePath: base });
  addPatch("p_nine_rows", "rows_nine", "mappings", { templatePath: base });
  addPatch("p_missing_column", "rows_missing_column", "mappings", { templatePath: base });
  addPatch("p_empty_rows", "rows_empty", "mappings", { templatePath: base });
  addPatch("p_unknown_handle", "rows", "stray", { templatePath: base });
  addPatch("p_no_inputs", undefined, "mappings", { templatePath: base });
  addPatch("p_wrong_type", undefined, "mappings", { templatePath: base });
  nodes.push(node("packs_for_wrong_type", "packedfiles", { textValue: "patch_mod.pack" }));
  edges.push(edge("packs_for_wrong_type", "p_wrong_type", "output", "input-table:mappings"));

  // Typed table columns.
  const typedRows: Record<string, { good: string[]; bad: string[][] }> = {
    typed_u32: { good: ["5", " 7 ", "4294967295", "0"], bad: [["-1"], ["1.5"], ["x"], ["4294967296"], [""]] },
    typed_i32: { good: ["-3", " 8 ", "2147483647"], bad: [["1.5"], ["abc"], ["2147483648"]] },
    typed_f32: { good: ["1.5", "-.25", "3.", "2E-2"], bad: [["1e"], [".e1"], ["0x10"], ["3.5e50"], ["abc"]] },
    typed_bool: { good: ["true", "false", "1", "0"], bad: [["yes"], ["2"], ["TRUE"]] },
  };
  for (const [name, { good, bad }] of Object.entries(typedRows)) {
    const templatePath = `whmm_patch_templates/${name}.wh3patchtemplate.json`;
    addRows(
      `${name}_rows`,
      good.map((value, index) => ({ key: `k${index}`, count: value })),
      ["key", "count"],
    );
    addPatch(`p_${name}`, `${name}_rows`, "typed", { templatePath });
    addSave(`p_${name}`);
    bad.forEach(([value], index) => {
      addRows(`${name}_bad${index}`, [{ key: "k", count: value }], ["key", "count"]);
      addPatch(`p_${name}_bad${index}`, `${name}_bad${index}`, "typed", { templatePath });
    });
  }

  // Template location: another pack, a missing pack, nothing selected, a path that is not a template, a missing entry.
  addPatch("p_other_pack", "rows", "mappings", {
    templatePath: "whmm_patch_templates/other.wh3patchtemplate.json",
    selectedPackName: "other_mod.pack",
  });
  addSave("p_other_pack");
  addPatch("p_owner_by_name", "rows", "mappings", { templatePath: base, selectedPackName: "PATCH_MOD.pack" });
  addPatch("p_ghost_pack", "rows", "mappings", { templatePath: base, selectedPackName: "ghost.pack" });
  addPatch("p_no_template", "rows", "mappings", { templatePath: "  " });
  addPatch("p_missing_entry", "rows", "mappings", {
    templatePath: "whmm_patch_templates/nothing.wh3patchtemplate.json",
  });
  addPatch("p_duplicate_entry", "rows", "mappings", { templatePath: "whmm_patch_templates/dup.wh3patchtemplate.json" });
  addPatch("p_backslash_path", "rows", "mappings", {
    templatePath: "whmm_patch_templates\\base.wh3patchtemplate.json",
  });
  addPatch("p_upper_path", "rows", "mappings", { templatePath: "WHMM_PATCH_TEMPLATES/BASE.WH3PATCHTEMPLATE.JSON" });

  const covered = new Set(nodes.map((item) => (item as { id: string }).id));
  void covered;

  return [
    await buildFixture({
      name: "native-patch-templates",
      description:
        "Native Patch: the template validation (duplicate keys, syntax, schema refusals of the manifest, semver, loader version and capabilities, identity, input declarations, payload files: reused, missing, wrong hash, wrong size, base64 and zero blocks), manifests of format 1, 2 and 3 with their canonical fingerprints (signatures, integer-like symbol names, upper-case RVA, a BOM), scalar bindings (ranges, types, key lists, unknown ids), typed table columns (u32, i32, f32 and bool texts, good and bad), rows the template cannot take (long key, bad character, too many rows, a missing column, empty rows, an unknown socket, no table input), the template location (owning pack, another pack, a missing pack, no path, a missing or duplicated entry, backslashes and upper case) and the saved contribution entries.",
      context: "launch",
      packs: {
        "patch_mod.pack": packEntries,
        "other_mod.pack": [
          textEntry(
            "whmm_patch_templates\\other.wh3patchtemplate.json",
            Buffer.from(JSON.stringify(template("hazard.other"))),
          ),
        ],
      },
      environment: { schemas: standardSchemas() },
      runs: [
        run(nodes, edges, {
          flowFileName: "whmmflows\\native_patch_templates",
          flowSourcePackName: "patch_mod.pack",
          nodeConfigs: configs,
        }),
      ],
      nodes: ["nativepatch", "customschema", "customrowsinput", "savechanges", "packedfiles"],
      rules: ["E3", "E9", "E10"],
    }),
  ];
};
void saveNode;

const mappingSchema = schemaOf([col("flag", "StringU8"), col("unit_set", "StringU8")]);

/** Data derived from a partial table never reaches a contribution, the schema edge of a template that cannot load, and stable names. */
export const nativePatchTaintCases = async () => {
  const templatePath = "whmm_patch_templates/base.wh3patchtemplate.json";
  const patch = (extra: Json = {}) => ({
    selectedPackName: "",
    templatePath,
    scalarValues: {},
    scalarOptionBindings: {},
    tableBindings: ["mappings"],
    ...extra,
  });
  return [
    await buildFixture({
      name: "native-patch-taint",
      description:
        "Native Patch refuses rows derived from a partial table (a terminal contribution skips Save Changes, so the node itself refuses: a partial-save refusal), takes the same rows from a complete table, offers its declared schema to a rows node and fails that node when the template cannot be loaded or has no such input, and names its contribution after the owning pack, the flow file and the node id (two nodes, two entries in one saved pack).",
      context: "launch",
      packs: {
        "patch_mod.pack": [
          textEntry(
            "whmm_patch_templates\\base.wh3patchtemplate.json",
            Buffer.from(JSON.stringify(template("taint.base"))),
          ),
          textEntry("whmm_patch_templates\\broken.wh3patchtemplate.json", "{"),
          dbEntry(
            mappingSchema,
            "partial_tables",
            "data__",
            [
              ["alpha", "set_a"],
              ["beta", "set_b"],
            ],
            5,
          ),
          dbEntry(mappingSchema, "clean_tables", "data__", [
            ["alpha", "set_a"],
            ["beta", "set_b"],
          ]),
        ],
      },
      environment: { schemas: { partial_tables: [mappingSchema], clean_tables: [mappingSchema] } },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "patch_mod.pack" }),
            node("partial", "tableselectiondropdown", { selectedTable: "partial_tables" }),
            node("clean", "tableselectiondropdown", { selectedTable: "clean_tables" }),
            node("patch_partial", "nativepatch", {}),
            node("patch_clean", "nativepatch", {}),
            node("patch_clean_two", "nativepatch", {}),
            node("patch_broken", "nativepatch", {}),
            node("schema_rows", "customrowsinput", {}),
            node("patch_schema_ok", "nativepatch", {}),
            node("schema_rows_broken", "customrowsinput", {}),
            node("patch_schema_broken", "nativepatch", {}),
            node("schema_rows_ghost", "customrowsinput", {}),
            node("patch_schema_ghost", "nativepatch", {}),
            saveNode("save_clean", "np_taint"),
            saveNode("save_clean_two", "np_taint"),
            saveNode("save_ok", "np_taint_schema"),
          ],
          [
            edge("packs", "partial"),
            edge("packs", "clean"),
            edge("partial", "patch_partial", "output", "input-table:mappings"),
            edge("clean", "patch_clean", "output", "input-table:mappings"),
            edge("clean", "patch_clean_two", "output", "input-table:mappings"),
            edge("clean", "patch_broken", "output", "input-table:mappings"),
            edge("patch_schema_ok", "schema_rows", "output-schema:mappings", "input-schema"),
            edge("schema_rows", "patch_schema_ok", "output", "input-table:mappings"),
            edge("patch_schema_broken", "schema_rows_broken", "output-schema:mappings", "input-schema"),
            edge("schema_rows_broken", "patch_schema_broken", "output", "input-table:mappings"),
            edge("patch_schema_ghost", "schema_rows_ghost", "output-schema:ghost", "input-schema"),
            edge("schema_rows_ghost", "patch_schema_ghost", "output", "input-table:mappings"),
            edge("patch_clean", "save_clean"),
            edge("patch_clean_two", "save_clean_two"),
            edge("patch_schema_ok", "save_ok"),
          ],
          {
            flowFileName: "whmmflows\\native_patch_taint",
            flowSourcePackName: "patch_mod.pack",
            nodeConfigs: {
              patch_partial: patch(),
              patch_clean: patch(),
              patch_clean_two: patch(),
              patch_broken: patch({ templatePath: "whmm_patch_templates/broken.wh3patchtemplate.json" }),
              schema_rows: { tableName: "rows_one", customRows: [{ flag: "gamma", unit_set: "set_g" }] },
              patch_schema_ok: patch(),
              schema_rows_broken: { tableName: "rows_two", customRows: [{ flag: "delta", unit_set: "set_d" }] },
              patch_schema_broken: patch({ templatePath: "whmm_patch_templates/broken.wh3patchtemplate.json" }),
              schema_rows_ghost: { tableName: "rows_three", customRows: [{ flag: "eps", unit_set: "set_e" }] },
              patch_schema_ghost: patch({ tableBindings: ["ghost"] }),
            },
          },
        ),
      ],
      nodes: ["nativepatch", "customrowsinput", "tableselectiondropdown", "savechanges", "packedfiles"],
      rules: ["E3", "E9", "E10"],
    }),
  ];
};
