import { baseModEntries, landUnits, LAND_ROWS, run, standardSchemas } from "./data";
import { buildFixture, dbEntry, dumpNode, edge, node, saveNode, textEntry } from "./lib";

const HUD_XML = `<root>
  <hierarchy><button id="close" x="1"/></hierarchy>
  <components>
    <group>
      <button id="close" dock_offset="0,0" label="Close &amp; exit" count="4" code="foo-123"/>
      <button id="open" label='Open'/>
    </group>
  </components>
</root>
`;

const xmlLocator = (elementName: string, attributes: Array<{ name: string; value: string }> = []) => [
  {
    id: `step_${elementName}`,
    elementName,
    attributes: attributes.map((attribute, index) => ({ ...attribute, id: `a${index}` })),
  },
];

const xmlNode = (id: string, extra: Record<string, unknown>) =>
  node(id, "editxmlfile", {
    targetMode: "path",
    filePath: "ui/layout/hud.xml",
    ignoreHierarchy: true,
    locatorSteps: xmlLocator("button", [{ name: "id", value: "close" }]),
    action: "setAttributes",
    attributeEdits: [],
    replacementXml: "",
    ...extra,
  });

export const packOpCases = async () => {
  const schemas = standardSchemas();
  return [
    await buildFixture({
      name: "edit-xml-file-node",
      description:
        "Edit XML File: set attributes (new, existing, escaped value), edit attributes (substring replace, regex with $<name> and $2, formula), replace element, hierarchy included or ignored, chaining on a previous output, BOM and CRLF, and the errors (no match, several matches, bad input, missing file, no path).",
      packs: {
        "xml_mod.pack": [
          textEntry("ui\\layout\\hud.xml", HUD_XML),
          textEntry(
            "ui\\layout\\bom_crlf.xml",
            "﻿<root>\r\n  <components><item name='a'\r\n    keep=\"yes\"/></components>\r\n</root>\r\n",
          ),
          textEntry("ui\\layout\\many.xml", "<root><components><item/><item/></components></root>"),
        ],
      },
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "xml_mod.pack" }),
            xmlNode("set_attributes", {
              attributeEdits: [
                { id: "e1", name: "dock_offset", newValue: "5,6" },
                { id: "e2", name: "added", newValue: 'say "hi" & <go>\n' },
              ],
            }),
            xmlNode("edit_attributes", {
              action: "editAttributes",
              locatorSteps: xmlLocator("button", [{ name: "id", value: "close" }]),
              attributeEdits: [
                { id: "a1", name: "label", operation: "replace", match: "Close", newValue: "Shut" },
                {
                  id: "a2",
                  name: "code",
                  operation: "regexReplace",
                  match: "(?<prefix>foo)-(\\d+)",
                  newValue: "$<prefix>-$2-$2",
                },
                { id: "a3", name: "count", operation: "formula", newValue: "x * 2 + 1" },
              ],
            }),
            xmlNode("replace_element", {
              action: "replaceElement",
              locatorSteps: xmlLocator("button", [{ name: "id", value: "open" }]),
              replacementXml: '<LayoutEngine kind="x">replacement</LayoutEngine>',
            }),
            xmlNode("hierarchy_included", {
              ignoreHierarchy: false,
              locatorSteps: xmlLocator("hierarchy").concat(xmlLocator("button")),
              attributeEdits: [{ id: "h1", name: "x", newValue: "2" }],
            }),
            xmlNode("bom_crlf", {
              filePath: "ui/layout/bom_crlf.xml",
              locatorSteps: xmlLocator("item", [{ name: "name", value: "a" }]),
              attributeEdits: [
                { id: "b1", name: "name", newValue: "b" },
                { id: "b2", name: "extra", newValue: "1" },
              ],
            }),
            xmlNode("chained", {
              targetMode: "input",
              filePath: "ui/layout/hud.xml",
              locatorSteps: xmlLocator("button", [{ name: "id", value: "open" }]),
              attributeEdits: [{ id: "c1", name: "second_pass", newValue: "yes" }],
            }),
            xmlNode("no_match", {
              locatorSteps: xmlLocator("missing"),
              attributeEdits: [{ id: "n1", name: "n", newValue: "v" }],
            }),
            xmlNode("several", {
              filePath: "ui/layout/many.xml",
              locatorSteps: xmlLocator("item"),
              attributeEdits: [{ id: "s1", name: "n", newValue: "v" }],
            }),
            xmlNode("missing_file", { filePath: "ui/layout/absent.xml" }),
            xmlNode("no_path", { filePath: "" }),
            xmlNode("input_without_table", { targetMode: "input" }),
            saveNode("save_set", "xml_set"),
            saveNode("save_edit", "xml_edit"),
            saveNode("save_replace", "xml_replace"),
            saveNode("save_hierarchy", "xml_hierarchy"),
            saveNode("save_bom", "xml_bom"),
            saveNode("save_chained", "xml_chained"),
          ],
          [
            edge("packs", "set_attributes"),
            edge("packs", "edit_attributes"),
            edge("packs", "replace_element"),
            edge("packs", "hierarchy_included"),
            edge("packs", "bom_crlf"),
            edge("set_attributes", "chained"),
            edge("packs", "no_match"),
            edge("packs", "several"),
            edge("packs", "missing_file"),
            edge("packs", "no_path"),
            edge("packs", "input_without_table"),
            edge("set_attributes", "save_set"),
            edge("edit_attributes", "save_edit"),
            edge("replace_element", "save_replace"),
            edge("hierarchy_included", "save_hierarchy"),
            edge("bom_crlf", "save_bom"),
            edge("chained", "save_chained"),
          ],
        ),
      ],
      nodes: ["editxmlfile", "packedfiles", "savechanges"],
      rules: ["E10"],
    }),
    await buildFixture({
      name: "pack-file-operations",
      description:
        "Move Or Copy Files: copy, move, rename, delete, regex target with $1, {name}/{dir}, overwrite false (Left ... as it was), a required rule that matches nothing, a pack no rule touches, carrying every other file (raw DB table) along, the output named after the replaced pack (replacement), chaining a second node on the previous output, and refusing to write over a source pack that lives in the data folder.",
      packs: {
        "ops_mod.pack": [
          textEntry("script\\campaign\\mod\\alpha.lua", "alpha"),
          textEntry("script\\campaign\\mod\\beta.lua", "beta"),
          textEntry("ui\\icons\\unit.png", Buffer.from([1, 2, 3, 4])),
          dbEntry(landUnits, "land_units_tables", "data__", LAND_ROWS.slice(0, 2)),
        ],
        "untouched_mod.pack": [textEntry("readme.txt", "nothing here")],
      },
      dataModPacks: {
        "data_mod.pack": [textEntry("script\\data_mod.lua", "data"), textEntry("script\\other.lua", "other")],
      },
      environment: { schemas, enabledMods: ["ops_mod.pack", "untouched_mod.pack", "data_mod.pack"] },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "ops_mod.pack\nuntouched_mod.pack" }),
            node("data_packs", "packedfiles", { textValue: "data_mod.pack" }),
            node("ops", "packfileoperations", {
              fileOperations: [
                {
                  id: "o1",
                  operation: "copy",
                  targetMatch: "name",
                  target: "alpha.lua",
                  destination: "backup\\{name}",
                },
                {
                  id: "o2",
                  operation: "move",
                  targetMatch: "path",
                  target: "script\\campaign\\mod\\beta.lua",
                  destination: "script\\moved\\{name}",
                },
                {
                  id: "o3",
                  operation: "rename",
                  targetMatch: "name",
                  target: "unit.png",
                  destination: "unit_renamed.png",
                },
                {
                  id: "o4",
                  operation: "copy",
                  targetMatch: "regex",
                  target: "script\\\\campaign\\\\mod\\\\(\\w+)\\.lua",
                  destination: "regex\\$1_copy.lua",
                  overwrite: false,
                },
                {
                  id: "o5",
                  operation: "copy",
                  targetMatch: "name",
                  target: "alpha.lua",
                  destination: "ui\\icons\\unit_renamed.png",
                  overwrite: false,
                },
                { id: "o6", operation: "delete", targetMatch: "name", target: "nothing_like_this.txt", required: true },
                { id: "o7", operation: "delete", targetMatch: "name", target: "nothing_either.txt" },
              ],
            }),
            node("chained_ops", "packfileoperations", {
              fileOperations: [{ id: "c1", operation: "delete", targetMatch: "name", target: "alpha.lua" }],
            }),
            node("data_ops", "packfileoperations", {
              fileOperations: [
                {
                  id: "d1",
                  operation: "rename",
                  targetMatch: "name",
                  target: "data_mod.lua",
                  destination: "renamed.lua",
                },
              ],
            }),
            saveNode("save_ops", "ops_out"),
            saveNode("save_chained", "chained_ops_out"),
            saveNode("save_data_route", "data_route", { flowExecutionId: "" }),
            saveNode("save_data_flow", "data_flow"),
          ],
          [
            edge("packs", "ops"),
            edge("ops", "chained_ops"),
            edge("data_packs", "data_ops"),
            edge("ops", "save_ops"),
            edge("chained_ops", "save_chained"),
            edge("data_ops", "save_data_route"),
            edge("data_ops", "save_data_flow"),
          ],
        ),
      ],
      nodes: ["packfileoperations", "packedfiles", "savechanges"],
      rules: ["E10"],
      acceptedDifferences: ["D-B2"],
      rustExpected: {
        differences: ["D-B2"],
        note: "A manual run also reports every optional rule that matched nothing: the two that find no file, and o5, which only ever declined to overwrite.",
        edits: [
          {
            op: "set",
            path: "runs/0/nodes/ops/warnings",
            value: [
              "Left 'ui\\icons\\unit_renamed.png' as it was",
              "Rule targeting 'alpha.lua' matched nothing",
              "Rule targeting 'nothing_like_this.txt' matched nothing",
              "Rule targeting 'nothing_either.txt' matched nothing",
            ],
          },
        ],
      },
    }),
  ];
};
