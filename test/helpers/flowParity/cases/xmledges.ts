import { run, standardSchemas } from "./data";
import { buildFixture, edge, node, saveNode, textEntry } from "./lib";
import { baseModEntries, landUnits, LAND_ROWS } from "./data";
import { dbEntry } from "./lib";

type Json = Record<string, any>;

const step = (elementName: string, attributes: Array<[string, string]> = []) => ({
  id: `s_${elementName}`,
  elementName,
  attributes: attributes.map(([name, value], index) => ({ id: `a${index}`, name, value })),
});
const set = (name: string, newValue: string) => ({ id: `e_${name}`, name, newValue });
const edit = (name: string, operation: string, match: string, newValue: string) => ({
  id: `e_${name}`,
  name,
  operation,
  match,
  newValue,
});

const BASE = `<root><components><item id="t" a="1"/></components></root>`;
const TARGET = [step("item", [["id", "t"]])];

interface Case {
  id: string;
  xml?: string | Buffer;
  config?: Json;
}

/** A case: the xml to edit and the node's config (the default sets attribute `n` on `item id="t"`). */
const baseConfig = (): Json => ({
  targetMode: "path",
  ignoreHierarchy: true,
  locatorSteps: TARGET,
  action: "setAttributes",
  attributeEdits: [set("n", "v")],
  replacementXml: "",
});

const cases: Case[] = [
  // The scanner: accepted shapes.
  { id: "no_space_between_attributes", xml: `<root><components><item id="t"a="1"b='2'/></components></root>` },
  { id: "spaces_around_equals", xml: `<root><components><item id = "t"  a\t=\n'1' /></components></root>` },
  {
    id: "entities_in_values",
    xml: `<root><components><item id="t" a="x &amp; y &lt; &#65;&#x42; &quot;&apos;&gt;"/></components></root>`,
    config: { action: "editAttributes", attributeEdits: [edit("a", "replace", "A", "Z")] },
  },
  {
    id: "entities_matched_by_locator",
    xml: `<root><components><item id="t&amp;u"/><item id="t"/></components></root>`,
    config: { locatorSteps: [step("item", [["id", "t&u"]])] },
  },
  {
    id: "comment_cdata_pi",
    xml: `<?xml version="1.0"?><?pi data?><!-- c --><root><!-- <item id="t"/> --><components><![CDATA[ <item id="t"/> ]]><item id="t"/></components></root>`,
  },
  {
    id: "doctype_subset",
    xml: `<!DOCTYPE root [ <!ENTITY a ">"> <!ELEMENT root ANY> ]><root><components><item id="t"/></components></root>`,
  },
  {
    id: "unicode_names_and_offsets",
    xml: `<root><components><émoji id="😀t" k="𝒳"/><item id="t" a="😀😀"/></components></root>`,
  },
  {
    id: "self_closing_root",
    xml: `<components id="t"/>`,
    config: { ignoreHierarchy: false, locatorSteps: [step("components", [["id", "t"]])] },
  },
  {
    id: "hierarchy_skipped",
    xml: `<root><hierarchy><components><item id="t"/></components></hierarchy><components><item id="t" a="outside"/></components></root>`,
  },
  {
    id: "hierarchy_included",
    xml: `<root><hierarchy><item id="t"/></hierarchy></root>`,
    config: { ignoreHierarchy: false },
  },
  {
    id: "two_components",
    xml: `<root><components><item id="t"/></components><components><item id="u"/></components></root>`,
  },
  { id: "two_matches", xml: `<root><components><item id="t"/><item id="t"/></components></root>` },
  {
    id: "nested_steps",
    xml: `<root><components><group id="g"><item id="t"/></group><item id="t" a="other"/></components></root>`,
    config: { locatorSteps: [step("group", [["id", "g"]]), step("item", [["id", "t"]])] },
  },
  {
    id: "wildcard_step",
    xml: `<root><components><any id="t"/></components></root>`,
    config: { locatorSteps: [step("*", [["id", "t"]])] },
  },
  { id: "no_components", xml: `<root><item id="t"/></root>` },
  {
    id: "bom_and_crlf",
    xml: Buffer.concat([
      Buffer.from([0xef, 0xbb, 0xbf]),
      Buffer.from(`<root>\r\n<components>\r\n<item id="t"\r\n      a="1"\r\n/>\r\n</components>\r\n</root>\r\n`),
    ]),
  },
  {
    id: "invalid_utf8_bytes",
    xml: Buffer.from([
      0x3c, 0x72, 0x6f, 0x6f, 0x74, 0x3e, 0x3c, 0x63, 0x6f, 0x6d, 0x70, 0x6f, 0x6e, 0x65, 0x6e, 0x74, 0x73, 0x3e, 0x3c,
      0x69, 0x74, 0x65, 0x6d, 0x20, 0x69, 0x64, 0x3d, 0x22, 0x74, 0x22, 0x20, 0x62, 0x61, 0x64, 0x3d, 0x22, 0xff, 0x22,
      0x2f, 0x3e, 0x3c, 0x2f, 0x63, 0x6f, 0x6d, 0x70, 0x6f, 0x6e, 0x65, 0x6e, 0x74, 0x73, 0x3e, 0x3c, 0x2f, 0x72, 0x6f,
      0x6f, 0x74, 0x3e,
    ]),
  },
  // The scanner: refusals.
  { id: "mismatched_close", xml: `<root><components></root></components>` },
  { id: "unclosed_element", xml: `<root><components>` },
  { id: "text_outside_root", xml: `<root><components/></root> tail` },
  { id: "text_before_root", xml: `head <root><components/></root>` },
  { id: "cdata_end_in_text", xml: `<root><components>a ]]> b</components></root>` },
  { id: "double_dash_comment", xml: `<root><!-- a -- b --><components/></root>` },
  { id: "unclosed_comment", xml: `<root><!-- never` },
  { id: "unsupported_declaration", xml: `<root><!ELEMENT x ANY><components/></root>` },
  { id: "lowercase_doctype", xml: `<!doctype root><root><components/></root>` },
  { id: "two_doctypes", xml: `<!DOCTYPE a><!DOCTYPE b><root><components/></root>` },
  { id: "doctype_after_root", xml: `<root><components/></root><!DOCTYPE a>` },
  { id: "doctype_unclosed", xml: `<!DOCTYPE root [ <!ENTITY a "x> <root/>` },
  { id: "declaration_not_first", xml: ` <?xml version="1.0"?><root><components/></root>` },
  { id: "declaration_twice", xml: `<?xml version="1.0"?><?xml version="1.0"?><root><components/></root>` },
  { id: "declaration_after_root", xml: `<root><components/></root><?xml version="1.0"?>` },
  { id: "uppercase_declaration", xml: `<?XML version="1.0"?><?XML again?><root><components/></root>` },
  { id: "pi_unclosed", xml: `<?pi never` },
  { id: "pi_without_name", xml: `<? ?><root><components/></root>` },
  { id: "second_root", xml: `<root><components/></root><other/>` },
  { id: "cdata_at_top", xml: `<![CDATA[x]]><root><components/></root>` },
  { id: "cdata_unclosed", xml: `<root><components><![CDATA[ never</components></root>` },
  { id: "unquoted_attribute", xml: `<root><components><item id=t/></components></root>` },
  { id: "less_than_in_value", xml: `<root><components><item id="a<b"/></components></root>` },
  { id: "unclosed_value", xml: `<root><components><item id="t/></components></root>` },
  { id: "unknown_entity", xml: `<root><components><item id="&foo;"/></components></root>` },
  { id: "lone_ampersand", xml: `<root><components>a & b</components></root>` },
  { id: "entity_upper_hex", xml: `<root><components><item id="&#X41;"/></components></root>` },
  { id: "char_ref_zero", xml: `<root><components><item id="&#0;"/></components></root>` },
  { id: "char_ref_huge", xml: `<root><components><item id="&#x110000;"/></components></root>` },
  { id: "char_ref_surrogate", xml: `<root><components><item id="&#xD800;"/></components></root>` },
  { id: "empty_char_ref", xml: `<root><components><item id="&#x;"/></components></root>` },
  { id: "control_character", xml: `<root><components>\u0001</components></root>` },
  { id: "control_in_attribute", xml: `<root><components><item id="a\u0002"/></components></root>` },
  { id: "bad_element_name", xml: `<root><components><1a/></components></root>` },
  { id: "space_after_lt", xml: `<root><components>< item/></components></root>` },
  { id: "space_after_close_lt", xml: `<root><components></ components></root>` },
  { id: "closing_with_attribute", xml: `<root><components></components x="1"></root>` },
  { id: "slash_not_closing", xml: `<root><components><item id="t" / ></components></root>` },
  { id: "duplicate_attribute", xml: `<root><components><item id="t" id="u"/></components></root>` },
  { id: "attribute_without_value", xml: `<root><components><item id="t" disabled/></components></root>` },
  { id: "start_tag_unclosed", xml: `<root><components><item id="t"` },
  { id: "start_tag_eof", xml: `<root><components><item` },
  { id: "empty_file", xml: `` },
  { id: "only_declaration", xml: `<?xml version="1.0"?>` },
  { id: "only_whitespace", xml: ` \n ` },
  // setAttributes layouts.
  {
    id: "set_multiline_lf",
    xml: `<root><components>\n  <item id="t"\n        a="1"\n  />\n</components></root>`,
    config: { attributeEdits: [set("n", "v"), set("m", "w")] },
  },
  {
    id: "set_multiline_crlf",
    xml: `<root><components>\r\n  <item id="t"\r\n        a="1"\r\n  />\r\n</components></root>`,
  },
  { id: "set_multiline_cr", xml: `<root><components>\r  <item id="t"\r        a="1"\r  />\r</components></root>` },
  { id: "set_trailing_newline", xml: `<root><components>\n  <item id="t" a="1"\n  >\n  </item>\n</components></root>` },
  {
    id: "set_single_quotes",
    xml: `<root><components><item id='t' a='1'/></components></root>`,
    config: { attributeEdits: [set("a", `it's "q"`), set("b", "x")] },
  },
  { id: "set_trailing_space", xml: `<root><components><item id="t"   /></components></root>` },
  {
    id: "set_no_attributes_element",
    xml: `<root><components><item/></components></root>`,
    config: { locatorSteps: [step("item")] },
  },
  {
    id: "set_escapes",
    xml: BASE,
    config: { attributeEdits: [set("a", `a&b<c>"d'\r\n\te`), set("new", `a&b<c>"d'\r\n\te`)] },
  },
  { id: "set_existing_and_new", xml: BASE, config: { attributeEdits: [set("a", "2"), set("z", "9"), set("y", "8")] } },
  { id: "set_with_open_close_tag", xml: `<root><components><item id="t"></item></components></root>` },
  // editAttributes.
  {
    id: "edit_replace_literal",
    xml: `<root><components><item id="t" a="aXbXc"/></components></root>`,
    config: { action: "editAttributes", attributeEdits: [edit("a", "replace", "X", "$&-")] },
  },
  {
    id: "edit_replace_default_operation",
    xml: `<root><components><item id="t" a="abc"/></components></root>`,
    config: { action: "editAttributes", attributeEdits: [{ id: "e", name: "a", match: "b", newValue: "B" }] },
  },
  {
    id: "edit_regex_patterns",
    xml: `<root><components><item id="t" a="wh_inf_a"/></components></root>`,
    config: {
      action: "editAttributes",
      attributeEdits: [edit("a", "regexReplace", "^wh_(?<kind>\\w+)_(\\w)$", "[$2/$1/$<kind>/$&/$$/$3/$`/$']")],
    },
  },
  {
    id: "edit_regex_empty_matches",
    xml: `<root><components><item id="t" a="ab"/></components></root>`,
    config: { action: "editAttributes", attributeEdits: [edit("a", "regexReplace", "x*", "-")] },
  },
  {
    id: "edit_regex_invalid",
    xml: BASE,
    config: { action: "editAttributes", attributeEdits: [edit("a", "regexReplace", "(", "x")] },
  },
  {
    id: "edit_formula",
    xml: `<root><components><item id="t" a="  2.5 " b="0x10" c="1e2"/></components></root>`,
    config: {
      action: "editAttributes",
      attributeEdits: [
        edit("a", "formula", "", "x * 2 + 1"),
        edit("b", "formula", "", "x / 3"),
        edit("c", "formula", "", "x ^ 2"),
      ],
    },
  },
  {
    id: "edit_formula_not_number",
    xml: BASE,
    config: {
      action: "editAttributes",
      attributeEdits: [edit("a", "formula", "", "x + 1"), edit("id", "formula", "", "x")],
    },
  },
  {
    id: "edit_formula_bad",
    xml: BASE,
    config: { action: "editAttributes", attributeEdits: [edit("a", "formula", "", "x +")] },
  },
  {
    id: "edit_missing_attribute",
    xml: BASE,
    config: { action: "editAttributes", attributeEdits: [edit("nope", "replace", "x", "y")] },
  },
  {
    id: "edit_unknown_operation",
    xml: BASE,
    config: { action: "editAttributes", attributeEdits: [edit("a", "shout", "x", "y")] },
  },
  {
    id: "edit_blank_rows_skipped",
    xml: BASE,
    config: { action: "editAttributes", attributeEdits: [edit("", "replace", "", ""), edit("a", "replace", "1", "2")] },
  },
  {
    id: "edit_only_blank_rows",
    xml: BASE,
    config: { action: "editAttributes", attributeEdits: [edit("", "replace", "", "")] },
  },
  {
    id: "edit_duplicate_name",
    xml: BASE,
    config: {
      action: "editAttributes",
      attributeEdits: [edit("a", "replace", "1", "2"), edit("a", "replace", "1", "3")],
    },
  },
  {
    id: "edit_no_change",
    xml: BASE,
    config: { action: "editAttributes", attributeEdits: [edit("a", "replace", "zzz", "y")] },
  },
  {
    id: "edit_two_attributes_one_quote",
    xml: `<root><components><item id='t' a="1" b='2'/></components></root>`,
    config: {
      action: "editAttributes",
      attributeEdits: [edit("a", "replace", "1", `"q"`), edit("b", "replace", "2", `'q'`)],
    },
  },
  // replaceElement.
  {
    id: "replace_self_closing",
    xml: BASE,
    config: {
      action: "replaceElement",
      attributeEdits: [],
      replacementXml: `<item id="t" replaced="yes"><child/></item>`,
    },
  },
  {
    id: "replace_with_children",
    xml: `<root><components><item id="t"><x/><y>text</y></item></components></root>`,
    config: { action: "replaceElement", attributeEdits: [], replacementXml: `<?xml version="1.0"?><!-- c --><other/>` },
  },
  {
    id: "replace_invalid_xml",
    xml: BASE,
    config: { action: "replaceElement", attributeEdits: [], replacementXml: `<item>` },
  },
  {
    id: "replace_two_roots",
    xml: BASE,
    config: { action: "replaceElement", attributeEdits: [], replacementXml: `<a/><b/>` },
  },
  {
    id: "replace_makes_root_invalid",
    xml: `<item id="t"/>`,
    config: { ignoreHierarchy: false, action: "replaceElement", attributeEdits: [], replacementXml: `<a/><b/>` },
  },
  { id: "replace_blank", xml: BASE, config: { action: "replaceElement", attributeEdits: [], replacementXml: "  " } },
  {
    id: "replace_dollar",
    xml: BASE,
    config: { action: "replaceElement", attributeEdits: [], replacementXml: `<item id="$&" a="$$"/>` },
  },
  // Configuration.
  { id: "config_no_steps", config: { locatorSteps: [] } },
  { id: "config_step_not_object", config: { locatorSteps: [null] } },
  { id: "config_step_name_number", config: { locatorSteps: [{ id: "x", elementName: 5, attributes: [] }] } },
  { id: "config_step_bad_name", config: { locatorSteps: [step("1bad")] } },
  {
    id: "config_step_name_padded",
    config: {
      locatorSteps: [{ id: "x", elementName: "  item  ", attributes: [{ id: "a", name: " id ", value: "t" }] }],
    },
  },
  {
    id: "config_attribute_blank_name",
    config: { locatorSteps: [{ id: "x", elementName: "item", attributes: [{ id: "a", name: " ", value: "t" }] }] },
  },
  {
    id: "config_attribute_bad_name",
    config: { locatorSteps: [{ id: "x", elementName: "item", attributes: [{ id: "a", name: "1x", value: "t" }] }] },
  },
  {
    id: "config_attribute_twice",
    config: {
      locatorSteps: [
        step("item", [
          ["id", "t"],
          ["id", "u"],
        ]),
      ],
    },
  },
  {
    id: "config_attribute_blank_value",
    config: { locatorSteps: [{ id: "x", elementName: "item", attributes: [{ id: "a", name: "id", value: "  " }] }] },
  },
  { id: "config_attributes_number", config: { locatorSteps: [{ id: "x", elementName: "item", attributes: 5 }] } },
  { id: "config_attributes_true", config: { locatorSteps: [{ id: "x", elementName: "item", attributes: true }] } },
  {
    id: "config_attributes_object",
    config: { locatorSteps: [{ id: "x", elementName: "item", attributes: { a: 1 } }] },
  },
  { id: "config_attributes_text", config: { locatorSteps: [{ id: "x", elementName: "item", attributes: "ab" }] } },
  { id: "config_attributes_zero", config: { locatorSteps: [{ id: "x", elementName: "item", attributes: 0 }] } },
  { id: "config_set_no_edits", config: { attributeEdits: [] } },
  { id: "config_set_blank_value", config: { attributeEdits: [set("n", " ")] } },
  { id: "config_set_bad_name", config: { attributeEdits: [set("1n", "v")] } },
  { id: "config_set_twice", config: { attributeEdits: [set("n", "v"), set(" n ", "w")] } },
  { id: "config_set_not_object", config: { attributeEdits: [null] } },
  { id: "config_edit_no_edits", config: { action: "editAttributes", attributeEdits: [] } },
  {
    id: "config_edit_not_text",
    config: { action: "editAttributes", attributeEdits: [{ id: "x", name: "a", newValue: 5 }] },
  },
  {
    id: "config_edit_missing_match",
    config: { action: "editAttributes", attributeEdits: [{ id: "x", name: "a", newValue: "v" }] },
  },
  {
    id: "config_edit_formula_without_value",
    config: { action: "editAttributes", attributeEdits: [edit("a", "formula", "x", " ")] },
  },
  {
    id: "config_edit_bad_name",
    config: { action: "editAttributes", attributeEdits: [edit("1a", "replace", "x", "y")] },
  },
  {
    id: "config_edit_operation_number",
    config: {
      action: "editAttributes",
      attributeEdits: [{ id: "x", name: "a", operation: 7, match: "1", newValue: "2" }],
    },
  },
  { id: "config_action_unknown", config: { action: "explode" } },
  { id: "config_target_mode", config: { targetMode: "somewhere" } },
  { id: "config_path_blank", config: { filePathOverride: "  " } },
  { id: "config_missing_ignore_hierarchy", config: { ignoreHierarchy: undefined } },
  { id: "config_missing_replacement", config: { replacementXml: undefined } },
  { id: "config_missing_steps", config: { locatorSteps: undefined } },
  { id: "config_input_mode_on_packs", config: { targetMode: "input" } },
  { id: "config_missing_file", config: { filePathOverride: "ui/x/not_there.xml" } },
];

export const xmlEdgeCases = async () => {
  const entries = cases.map((item) => textEntry(`ui\\x\\${item.id}.xml`, item.xml ?? BASE));
  const nodes: ReturnType<typeof node>[] = [node("packs", "packedfiles", { textValue: "xml_mod.pack" })];
  const edges: ReturnType<typeof edge>[] = [];
  for (const item of cases) {
    const config: Json = { ...baseConfig(), ...(item.config ?? {}) };
    const override = config.filePathOverride as string | undefined;
    delete config.filePathOverride;
    config.filePath = override ?? `ui/x/${item.id}.xml`;
    for (const key of Object.keys(config)) if (config[key] === undefined) delete config[key];
    nodes.push(node(`x_${item.id}`, "editxmlfile", config));
    edges.push(edge("packs", `x_${item.id}`));
  }
  // Which results are saved: the layout ones and a few that must not change.
  const saved = [
    "set_multiline_lf",
    "set_multiline_crlf",
    "set_multiline_cr",
    "set_trailing_newline",
    "set_single_quotes",
    "set_escapes",
    "bom_and_crlf",
    "invalid_utf8_bytes",
    "edit_regex_patterns",
    "edit_formula",
    "replace_with_children",
    "unicode_names_and_offsets",
    "entities_in_values",
    "edit_no_change",
  ];
  saved.forEach((id, index) => {
    nodes.push(saveNode(`save_${id}`, `xml_${index}`));
    edges.push(edge(`x_${id}`, `save_${id}`));
  });
  return [
    await buildFixture({
      name: "edit-xml-file-scanner",
      engineText: [
        {
          path: "runs/0/nodes/x_edit_formula_bad/error",
          prefix: "Could not edit XML attribute 'a': Formula evaluation failed: ",
          source: "V8 SyntaxError of the formula",
        },
        {
          path: "runs/0/nodes/x_edit_regex_invalid/error",
          prefix: "Invalid XML attribute regular expression '(': Invalid regular expression: /(/g: ",
          source: "V8 regular expression error",
        },
      ],
      description:
        "Edit XML File: every shape and refusal of the hand-written scanner (attribute spacing and quotes, entity references and character references, comments, CDATA, processing instructions, doctype subsets, UTF-16 offsets of non-BMP text, a BOM and CRLF, invalid UTF-8 bytes read lossily, text and roots outside the document element, bad names, duplicate attributes, unclosed markup), the locator (hierarchy skipping, nested steps, wildcard, no or several matches), the layout of added attributes (LF, CRLF, CR, single quotes, a closing tag), the three attribute operations (literal, regex with $ patterns, formulas), replaceElement, and every configuration error.",
      packs: { "xml_mod.pack": entries },
      environment: { schemas: standardSchemas() },
      runs: [run(nodes, edges)],
      nodes: ["editxmlfile", "packedfiles", "savechanges"],
      rules: ["E10"],
    }),
  ];
};

const marked = (marker: string) => `<root><components><item id="t" a="${marker}"/></components></root>`;

/** Where the file is found (mod load order, vanilla stand-ins, previous output) and what the result looks like. */
export const xmlTargetCases = async () => {
  const config = (extra: Json = {}): Json => ({ ...baseConfig(), ...extra });
  const nodes = [
    node("all", "allenabledmods"),
    node("low", "packedfiles", { textValue: "a_low_mod.pack" }),
    node("ghost", "packedfiles", { textValue: "ghost_mod.pack" }),
    node("units", "tableselection", { textValue: "land_units_tables" }),
    node("ops", "packfileoperations", {
      fileOperations: [
        {
          id: "c1",
          operation: "copy",
          targetMatch: "path",
          target: "ui\\layout\\shared.xml",
          destination: "out\\copied.xml",
        },
        {
          id: "c2",
          operation: "copy",
          targetMatch: "path",
          target: "ui\\layout\\shared.xml",
          destination: "out\\second.xml",
        },
      ],
    }),
    node("x_shared", "editxmlfile", config({ filePath: "UI/Layout/shared.xml" })),
    node("x_both", "editxmlfile", config({ filePath: "ui\\layout\\\\both.xml" })),
    node("x_vanilla_only", "editxmlfile", config({ filePath: "ui/layout/vanilla_only.xml" })),
    node("x_low_only", "editxmlfile", config({ filePath: "ui/layout/low_only.xml" })),
    node("x_low_from_all", "editxmlfile", config({ filePath: "ui/layout/low_only.xml" })),
    node("x_missing", "editxmlfile", config({ filePath: "ui/layout/absent.xml" })),
    node("x_ghost", "editxmlfile", config({ filePath: "ui/layout/shared.xml" })),
    node("x_from_ops", "editxmlfile", config({ filePath: "OUT\\Copied.xml" })),
    node("x_input_two", "editxmlfile", config({ targetMode: "input", filePath: "" })),
    node("x_path_none", "editxmlfile", config({ filePath: "out/none.xml" })),
    node("x_on_table", "editxmlfile", config({ filePath: "x" })),
    node("x_input_on_table", "editxmlfile", config({ targetMode: "input", filePath: "" })),
    node("x_chain_first", "editxmlfile", config({ filePath: "out/copied.xml" })),
    node(
      "x_chain_second",
      "editxmlfile",
      config({ targetMode: "input", filePath: "", attributeEdits: [set("second", "2")] }),
    ),
    node("x_wrong_input", "editxmlfile", config({ filePath: "x" })),
    node("trash", "removetables", { tablesToRemove: [] }),
    saveNode("save_shared", "xml_targets_shared"),
    saveNode("save_vanilla", "xml_targets_vanilla"),
    saveNode("save_chain", "xml_targets_chain"),
  ];
  const edges = [
    edge("all", "x_shared"),
    edge("all", "x_both"),
    edge("all", "x_vanilla_only"),
    edge("low", "x_low_only"),
    edge("all", "x_low_from_all"),
    edge("all", "x_missing"),
    edge("ghost", "x_ghost"),
    edge("low", "ops"),
    edge("ops", "x_from_ops"),
    edge("ops", "x_input_two"),
    edge("ops", "x_path_none"),
    edge("units", "x_on_table"),
    edge("units", "x_input_on_table"),
    edge("ops", "x_chain_first"),
    edge("x_chain_first", "x_chain_second"),
    edge("trash", "x_wrong_input"),
    edge("x_shared", "save_shared"),
    edge("x_vanilla_only", "save_vanilla"),
    edge("x_chain_second", "save_chain"),
  ];
  return [
    await buildFixture({
      name: "edit-xml-file-targets",
      description:
        "Edit XML File finding its file: the higher load-order mod wins over a lower one, a mod copy beats the vanilla stand-in, a vanilla-only file is edited under its lower-case index name, upper case and doubled separators in the path, a missing file, a pack that is not loaded, a previous output chosen by path or as the only file (two files, none, a database table without bytes), edits chained, and the saved results.",
      packs: {
        "a_low_mod.pack": [
          textEntry("ui\\layout\\shared.xml", marked("low")),
          textEntry("ui\\layout\\low_only.xml", marked("low only")),
          textEntry("ui\\layout\\Both.xml", marked("low both")),
          dbEntry(landUnits, "land_units_tables", "data__", LAND_ROWS.slice(0, 1)),
        ],
        "b_high_mod.pack": [textEntry("ui\\layout\\shared.xml", marked("high"))],
      },
      dataPacks: {
        "db.pack": [
          textEntry("ui\\layout\\vanilla_only.xml", marked("vanilla")),
          textEntry("ui\\layout\\both.xml", marked("vanilla both")),
          textEntry("ui\\layout\\shared.xml", marked("vanilla")),
        ],
      },
      environment: {
        schemas: standardSchemas(),
        vanillaPackNames: ["db.pack"],
        enabledMods: ["a_low_mod.pack", "b_high_mod.pack"],
      },
      runs: [run(nodes, edges)],
      nodes: [
        "editxmlfile",
        "packedfiles",
        "allenabledmods",
        "packfileoperations",
        "removetables",
        "savechanges",
        "tableselection",
      ],
      rules: ["E10"],
    }),
  ];
};
