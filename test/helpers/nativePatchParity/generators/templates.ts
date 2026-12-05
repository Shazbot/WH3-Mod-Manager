import { readFileSync } from "node:fs";
import path from "node:path";

import { bytesOf, padded } from "../bytes";
import { lz4Frame } from "../codecs";
import { encode, scalarInput, template } from "../manifests";
import type { PackEntrySpec, PackSpec, TemplatesIpcInput } from "../types";
import { e } from "./plannerKit";

const out: TemplatesIpcInput[] = [];
const repoFile = (...parts: string[]) => readFileSync(path.join(__dirname, "..", "..", "..", "..", ...parts));
const tpl = (id: string, version = "1.0.0", options: Parameters<typeof template>[1] = {}) =>
  encode(template(version, { id, ...options }));

const fixture = (
  name: string,
  covers: string[],
  description: string,
  entries: PackEntrySpec[],
  extra: Partial<PackSpec> = {},
) =>
  out.push({
    kind: "templates-ipc",
    name: `templates-${name}`,
    description,
    covers: ["s8.templates-ipc", ...covers],
    windowsOnly: true,
    pack: { id: "pack", fileName: "templates.pack", format: "pack", priority: 0, entries, ...extra },
  });

fixture(
  "two-out-of-path-order",
  ["s8.templates.sorted"],
  "two templates written z then a: the result is sorted by path with the ordinal compare",
  [
    e("whmm_patch_templates/z.wh3patchtemplate.json", tpl("z.flow")),
    e("whmm_patch_templates/a.wh3patchtemplate.json", tpl("a.flow", "2.0.0")),
  ],
);
fixture(
  "same-path-different-spelling-keeps-file-order",
  ["s8.templates.sorted"],
  "two entries with the same path once separators are normalized: the sort is stable, file order stays",
  [
    e("whmm_patch_templates\\same.wh3patchtemplate.json", tpl("first.flow")),
    e("whmm_patch_templates/same.wh3patchtemplate.json", tpl("second.flow")),
  ],
);
fixture(
  "name-forms",
  ["s8.templates.names"],
  "backslash, a leading slash and upper case names match; the path is reported with slashes (the leading slash stays)",
  [
    e("whmm_patch_templates\\b.wh3patchtemplate.json", tpl("b.flow")),
    e("/whmm_patch_templates/c.wh3patchtemplate.json", tpl("c.flow")),
    e("WHMM_PATCH_TEMPLATES/D.WH3PATCHTEMPLATE.JSON", tpl("d.flow")),
  ],
);
fixture(
  "non-matching-names-ignored",
  ["s8.templates.names"],
  "wrong folder, wrong suffix and a nested folder (which matches)",
  [
    e("whmm_patch_templates/x.json", tpl("x.flow")),
    e("other/x.wh3patchtemplate.json", tpl("y.flow")),
    e("whmm_patch_templates/.wh3patchtemplate.json", tpl("empty.flow")),
    e("whmm_patch_templates/sub/n.wh3patchtemplate.json", tpl("nested.flow")),
    e("whmm_patches/p.wh3patch.json", "{}"),
  ],
);
fixture(
  "invalid-entries-are-per-entry-errors",
  ["s8.templates.errors"],
  "an invalid template, invalid JSON and an invalid UTF-8 file become errors with the raw entry name; the valid one is listed",
  [
    e("whmm_patch_templates\\good.wh3patchtemplate.json", tpl("good.flow")),
    e(
      "whmm_patch_templates\\bad.wh3patchtemplate.json",
      encode({ format: "wh3-native-patch-template", format_version: 1, extra: true }),
    ),
    e("whmm_patch_templates/broken.wh3patchtemplate.json", "{not json"),
    e("whmm_patch_templates/utf8.wh3patchtemplate.json", Buffer.from([0x7b, 0xff, 0x7d])),
  ],
);
fixture(
  "scalar-descriptors",
  ["s8.templates.descriptors"],
  "scalar inputs of every type: type, default, min, max, capacity and max_key_bytes (absent fields are dropped)",
  [
    e(
      "whmm_patch_templates/scalars.wh3patchtemplate.json",
      tpl("scalars.flow", "1.0.0", {
        extraStateBytes: 400,
        scalars: [
          scalarInput("flag", { type: "bool", default: true }, 0),
          scalarInput("count", { type: "u32", default: 3, min: 0, max: 99 }, 1),
          scalarInput("delta", { type: "i32", default: -2, min: -10, max: 10 }, 2),
          scalarInput("ratio", { type: "f32", default: 0.5, min: 0, max: 1 }, 3),
          {
            input: "keys",
            parameter: {
              id: "keys",
              type: "ascii_key_list",
              default: ["a", "b"],
              capacity: 4,
              max_key_bytes: 7,
              count_at: { block: "state", offset: 276 },
              entries_at: { block: "state", offset: 280 },
            },
          },
        ],
      }),
    ),
  ],
);
fixture(
  "table-descriptor-columns",
  ["s8.templates.descriptors"],
  "the table descriptor keeps every input field and adds the parameter's columns",
  [e("whmm_patch_templates/t.wh3patchtemplate.json", tpl("tables.flow", "1.0.0", { maxRows: 4, capacity: 16 }))],
);
fixture(
  "scalars-only-template-has-no-tables",
  ["s8.templates.descriptors"],
  "a template with no table input: tables is empty",
  [
    e(
      "whmm_patch_templates/s.wh3patchtemplate.json",
      tpl("scalaronly.flow", "1.0.0", {
        tables: false,
        scalars: [scalarInput("count", { type: "u32", default: 1, min: 0, max: 5 }, 0)],
      }),
    ),
  ],
);
fixture(
  "compressed-entry",
  ["s8.templates.names"],
  "a template stored as an LZ4 frame",
  (() => {
    const bytes = tpl("lz4.flow");
    return [
      e(
        "whmm_patch_templates/lz4.wh3patchtemplate.json",
        lz4Frame([{ stored: bytes }], bytes, { contentSize: "auto" }),
        { compressed: true },
      ),
    ];
  })(),
);
fixture(
  "compressed-undecodable",
  ["s8.templates.errors"],
  "an undecodable compressed entry: the decode failure text goes to errors",
  [e("whmm_patch_templates/bad.wh3patchtemplate.json", Buffer.alloc(12, 0xaa), { compressed: true })],
);
fixture("entry-over-8mib", ["s8.templates.errors"], "an uncompressed entry larger than the 8 MiB bound", [
  e("whmm_patch_templates/big.wh3patchtemplate.json", padded(tpl("big.flow").toString("utf8"), 8 * 1024 * 1024 + 1)),
]);
fixture("no-templates", ["s8.templates.names"], "a pack without templates", [e("script/x.lua", "x")]);
fixture(
  "pack-missing",
  ["s8.templates.unreadable"],
  "the pack path does not exist: readPack swallows the open error, so the call succeeds with no templates",
  [],
  { missing: true },
);
fixture("not-a-pack", ["s8.templates.unreadable"], "a file that is not a pack", [], {
  rawFile: bytesOf("this is not a pack file, just text of some length to pass the header size check...."),
});
fixture(
  "docs-example-data-only",
  ["s8.templates.docs"],
  "docs/examples/native-patch-flow/data-only.wh3patchtemplate.json packed into a synthetic pack",
  [
    e(
      "whmm_patch_templates/data-only.wh3patchtemplate.json",
      repoFile("docs", "examples", "native-patch-flow", "data-only.wh3patchtemplate.json"),
    ),
  ],
);
fixture(
  "docs-example-target-unit-sets",
  ["s8.templates.docs"],
  "docs/examples/target-unit-sets template (208 KB, format 3, a 100000-row table) packed into a synthetic pack",
  [
    e(
      "whmm_patch_templates/target_unit_sets.experimental.wh3patchtemplate.json",
      repoFile("docs", "examples", "target-unit-sets", "target_unit_sets.experimental.wh3patchtemplate.json"),
    ),
  ],
);

export const templateFixtures = (): TemplatesIpcInput[] => out;
