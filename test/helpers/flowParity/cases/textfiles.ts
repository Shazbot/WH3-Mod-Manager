import { baseModEntries, run, standardSchemas } from "./data";
import { buildFixture, dbEntry, edge, node, saveNode, textEntry, type PackEntry } from "./lib";
import { landUnits } from "./data";

const SEL_DOC =
  '<ui id="root"><panel id="main" class="big wide" data-x="1"><button class="ok"/><button class="cancel" disabled="true"/><label>Hi &amp; bye</label></panel><panel id="side"><button class="ok extra"/></panel></ui>';

/** Each selector gets its own copy of the document, so a rule's matches never overlap another rule's. */
const SELECTORS: Array<{ selector: string; operation?: string; value?: string; required?: boolean }> = [
  { selector: "button" },
  { selector: "#main" },
  { selector: ".ok" },
  { selector: "button[disabled]" },
  { selector: '[class~="wide"]' },
  { selector: "ui button.cancel" },
  { selector: "panel > button.ok" },
  { selector: "button:first-child" },
  { selector: "button:not(.ok)" },
  { selector: "button:nth-child(2)" },
  { selector: "panel:has(.extra)" },
  { selector: ".cancel + label" },
  { selector: "button, label" },
  { selector: '[id^="ma"]' },
  { selector: ":root" },
  { selector: "panel:last-child" },
  { selector: 'label:contains("bye")' },
  { selector: "nothing_here", required: true },
  { selector: "button[", required: true },
  { selector: "label", operation: "replace", value: "<label>replaced &amp; new</label>" },
  { selector: "label", operation: "delete" },
  { selector: "label", operation: "insertBefore", value: "<!-- before -->" },
  { selector: "label", operation: "insertAfter", value: "<after/>" },
  { selector: "#side", operation: "setAttribute", value: "a \"quoted\" & <odd> 'value' é" },
];

const selectorEntries = (): PackEntry[] =>
  SELECTORS.map((_, index) => textEntry(`sel\\s${String(index).padStart(2, "0")}.xml`, SEL_DOC));

const SER_FILES: Record<string, { text: string | Buffer; selector: string }> = {
  selfclosing: { text: "<root><a/><b></b><c x=\"1\"/><d x=''></d></root>", selector: "root" },
  entities: {
    text: '<root a="1 &amp; 2 &lt; 3 &gt; &quot; &#233; &#xe9; &apos;">text &amp; &lt;tag&gt; &#169; é 中</root>',
    selector: "root",
  },
  quotes: { text: "<root a='single' b=\"double\" c='it\"s'>x</root>", selector: "root" },
  cdata: { text: "<root><![CDATA[ <raw> & stuff ]]><x/></root>", selector: "root" },
  comments: {
    text: '<?xml version="1.0" encoding="utf-8"?><!-- top --><root><!-- inner --><?pi data?><x/></root>',
    selector: "root",
  },
  bom_crlf: { text: "﻿<root>\r\n  <a>1</a>\r\n</root>\r\n", selector: "root" },
  whitespace: { text: "<root>\n   <a>  spaced  </a>\n\t<b/>\n</root>", selector: "root" },
  namespaced: { text: '<ns:root xmlns:ns="urn:x" ns:a="1"><ns:child/></ns:root>', selector: "ns\\:root" },
  attribute_order: { text: '<root z="1" a="2" m="3"/>', selector: "root" },
  camel_case: { text: '<Root CamelAttr="1"><CamelChild/></Root>', selector: "Root" },
};

const FORMAT_DOC = '<root>\n<a   x="1"><b>t</b><!-- c --><c/></a>\n\n   <d>text<e/>more</d></root>';

const LUA_DOC = `function my_mod.setup()
  out("setup")
end
local function helper() return 1 end
if true then
  function inside_if() end
end
out("hello")
-- ANCHOR_START
-- ANCHOR_END
`;

const TEXT_DOC = "foo_12 bar_34 model=abc_def\nline two foo_56\nprice $5 and $& literal\n";

const textRule = (id: string, target: string, extra: Record<string, unknown>) => ({
  id,
  targetMatch: "name",
  target,
  mode: "text",
  selector: "",
  operation: "replace",
  ...extra,
});

export const textFileCases = async () => {
  const schemas = standardSchemas();
  return [
    await buildFixture({
      name: "text-files-xml-selectors",
      engineText: [
        {
          path: "runs/0/nodes/edit/warnings/0",
          prefix: "sel\\s18.xml invalid selector 'button[': ",
          source: "css-select / css-what parse error",
        },
      ],
      description:
        "Edit Text File, xml mode: tag, id, class, attribute, descendant, child, :first-child, :not, :nth-child, :has, adjacent sibling, comma list, :root, :contains, a no-match required rule, an invalid selector, and replace/delete/insert/setAttribute operations (cheerio today; Rust will use scraper/selectors). One document copy per rule.",
      packs: { "text_mod.pack": selectorEntries() },
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "text_mod.pack" }),
            node("edit", "edittextfile", {
              textFileRules: SELECTORS.map((rule, index) => ({
                id: `r${index}`,
                targetMatch: "name",
                target: `s${String(index).padStart(2, "0")}.xml`,
                mode: "xml",
                selector: rule.selector,
                operation: rule.operation ?? "setAttribute",
                attributeName: "mark",
                value: rule.value ?? "1",
                required: rule.required === true,
              })),
              textFileFormatter: "none",
            }),
            saveNode("save", "xml_selectors"),
          ],
          [edge("packs", "edit"), edge("edit", "save")],
        ),
      ],
      nodes: ["edittextfile", "packedfiles", "savechanges"],
      rules: ["E10"],
    }),
    await buildFixture({
      name: "text-files-xml-serialization",
      description:
        "Edit Text File setAttribute re-serializes the element: self-closing tags, entities, attribute quoting, CDATA, comments and processing instructions, BOM and CRLF, whitespace, namespaces, attribute order, case. Plus the three formatters (prettyXml, compactXml, autoIndent) on one messy document and one invalid document.",
      packs: {
        "text_mod.pack": [
          ...Object.entries(SER_FILES).map(([name, file]) => textEntry(`ser\\${name}.xml`, file.text)),
          textEntry("fmt\\messy.xml", FORMAT_DOC),
          textEntry("fmt\\crlf.xml", "<root>\r\n\t<a><b>t</b></a>\r\n</root>\r\n"),
          textEntry("fmt\\invalid.xml", "<root><a></root>"),
        ],
      },
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "text_mod.pack" }),
            node("edit", "edittextfile", {
              textFileRules: Object.entries(SER_FILES).map(([name, file]) => ({
                id: name,
                targetMatch: "name",
                target: `${name}.xml`,
                mode: "xml",
                selector: file.selector,
                operation: "setAttribute",
                attributeName: name === "attribute_order" ? "a" : "mark",
                value: name === "attribute_order" ? "changed" : "1",
              })),
              textFileFormatter: "none",
            }),
            ...(["prettyXml", "compactXml", "autoIndent"] as const).flatMap((formatter) => [
              node(`fmt_${formatter}`, "edittextfile", {
                textFileRules: ["messy.xml", "crlf.xml", "invalid.xml"].map((target) => ({
                  id: `fmt_${target}`,
                  targetMatch: "name",
                  target,
                  mode: "text",
                  selector: "<root>",
                  operation: "replace",
                  value: "<root>",
                })),
                textFileFormatter: formatter,
              }),
              saveNode(`save_${formatter}`, `fmt_${formatter}`),
            ]),
            saveNode("save", "xml_serialization"),
          ],
          [
            edge("packs", "edit"),
            edge("edit", "save"),
            ...(["prettyXml", "compactXml", "autoIndent"] as const).flatMap((formatter) => [
              edge("packs", `fmt_${formatter}`),
              edge(`fmt_${formatter}`, `save_${formatter}`),
            ]),
          ],
        ),
      ],
      nodes: ["edittextfile", "packedfiles", "savechanges"],
      rules: ["E10"],
    }),
    await buildFixture({
      name: "text-files-lua-and-text",
      engineText: [
        {
          path: "runs/0/nodes/text/warnings/0",
          prefix: "text\\notes.txt invalid regular expression '[': ",
          source: "V8 RegExp SyntaxError",
        },
        {
          path: "runs/0/nodes/text/warnings/1",
          prefix: "text\\other\\notes.txt invalid regular expression '[': ",
          source: "V8 RegExp SyntaxError",
        },
      ],
      description:
        "Edit Text File: Lua function selectors (plain, local, nested in if, missing), literal text insert before/after/between anchors, regexReplace with $1, $<name>, $&, $$ expansion and an invalid regex, skipIfContains and skipConditions guards, target matching by path and regex, required and optional rules that match nothing (a manual run hides the optional one today: D-B2), chaining a second node on the previous output, and a no-rule node.",
      packs: {
        "text_mod.pack": [
          textEntry("script\\boot.lua", LUA_DOC),
          textEntry("text\\notes.txt", TEXT_DOC),
          textEntry("text\\guarded.txt", "already has MARKER here\nplain line\n"),
          textEntry("text\\other\\notes.txt", "foo_99 elsewhere\n"),
        ],
      },
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "text_mod.pack" }),
            node("lua", "edittextfile", {
              textFileRules: [
                textRule("l1", "boot.lua", {
                  mode: "lua",
                  selector: "function my_mod.setup",
                  operation: "replace",
                  value: "-- removed\n",
                }),
                textRule("l2", "boot.lua", {
                  mode: "lua",
                  selector: "function helper",
                  operation: "insertBefore",
                  value: "-- before helper\n",
                }),
                textRule("l3", "boot.lua", {
                  mode: "lua",
                  selector: "function inside_if",
                  operation: "delete",
                  required: true,
                }),
                textRule("l4", "boot.lua", {
                  mode: "text",
                  selector: 'out("hello")',
                  operation: "insertAfter",
                  value: '\nout("after")',
                }),
                textRule("l5", "boot.lua", {
                  mode: "text",
                  selector: "-- ANCHOR_START",
                  selectorEnd: "-- ANCHOR_END",
                  operation: "insertBetween",
                  value: "\nbetween()\n",
                }),
              ],
              textFileFormatter: "none",
            }),
            node("text", "edittextfile", {
              textFileRules: [
                textRule("t1", "text\\notes.txt", {
                  targetMatch: "path",
                  selector: "([a-z]+)_(\\d+)",
                  operation: "regexReplace",
                  value: "$2-$1",
                }),
                textRule("t2", "text\\notes.txt", {
                  targetMatch: "path",
                  selector: "model=(?<model>[a-z_]+)",
                  operation: "regexReplace",
                  value: "model=<$<model>>$$&",
                }),
                textRule("t3", "notes.txt", { selector: "price \\$5", operation: "regexReplace", value: "cost $&!" }),
                textRule("t4", "notes.txt", { selector: "[", operation: "regexReplace", value: "x" }),
                textRule("t5", "^text\\\\other\\\\", {
                  targetMatch: "regex",
                  selector: "foo_99",
                  operation: "replace",
                  value: "regex_target",
                }),
                textRule("t6", "guarded.txt", {
                  selector: "plain",
                  operation: "insertAfter",
                  value: " MARKER",
                  skipIfContains: "MARKER",
                }),
                textRule("t7", "guarded.txt", {
                  selector: "line",
                  operation: "insertBefore",
                  value: ">> ",
                  skipConditions: [
                    { id: "c1", value: "nothing_here" },
                    { id: "c2", value: "plain", operator: "and" },
                    { id: "c3", value: "MARKER", operator: "or" },
                  ],
                }),
                textRule("t8", "missing.txt", { selector: "x", operation: "replace", value: "y", required: true }),
                textRule("t9", "notes.txt", { selector: "no such text", operation: "replace", value: "y" }),
              ],
              textFileFormatter: "none",
            }),
            node("chained", "edittextfile", {
              textFileRules: [
                {
                  id: "c1",
                  targetMatch: "input",
                  target: "",
                  mode: "text",
                  selector: "-- removed",
                  operation: "replace",
                  value: "-- removed twice",
                },
                {
                  id: "c2",
                  targetMatch: "name",
                  target: "guarded.txt",
                  mode: "text",
                  selector: ">> ",
                  operation: "delete",
                },
              ],
              textFileFormatter: "none",
            }),
            node("no_rules", "edittextfile", { textFileRules: [] }),
            saveNode("save_lua", "text_lua"),
            saveNode("save_text", "text_text"),
            saveNode("save_chained", "text_chained"),
            saveNode("save_no_rules", "text_no_rules"),
          ],
          [
            edge("packs", "lua"),
            edge("packs", "text"),
            edge("lua", "chained"),
            edge("packs", "no_rules"),
            edge("lua", "save_lua"),
            edge("text", "save_text"),
            edge("chained", "save_chained"),
            edge("no_rules", "save_no_rules"),
          ],
        ),
      ],
      nodes: ["edittextfile", "packedfiles", "savechanges"],
      rules: ["E10"],
      bugs: ["B1", "B2"],
      acceptedDifferences: ["D-B2"],
      rustExpected: {
        differences: ["D-B2"],
        note: "A manual run reports the optional rules that matched nothing as well (TS hides them because an execution context exists).",
        edits: [
          {
            op: "set",
            path: "runs/0/nodes/text/warnings",
            value: [
              "text\\notes.txt invalid regular expression '[': Invalid regular expression: /[/g: Unterminated character class",
              "text\\other\\notes.txt invalid regular expression '[': Invalid regular expression: /[/g: Unterminated character class",
              "Rule targeting 'missing.txt' with selector 'x' matched nothing",
              "Rule targeting 'notes.txt' with selector 'no such text' matched nothing",
            ],
          },
        ],
      },
    }),
    await buildFixture({
      name: "text-files-lossy-and-overlap",
      description:
        "Edit Text File on a file that is not valid UTF-8 (decoded lossily and rewritten with U+FFFD today; Rust skips it with a warning: D-B21) and nested XML matches that overlap (corrupt output today; Rust reports an error: D-B21). A BOM and CRLF file edited by text rules keeps both.",
      packs: {
        "text_mod.pack": [
          textEntry(
            "bad\\latin1.txt",
            Buffer.concat([Buffer.from("caf"), Buffer.from([0xe9]), Buffer.from(" au lait\n")]),
          ),
          textEntry("bad\\overlap.xml", "<a><a><b/></a></a>"),
          textEntry(
            "ok\\bom_crlf.txt",
            Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from("one\r\ntwo\r\n")]),
          ),
        ],
      },
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "text_mod.pack" }),
            node("lossy", "edittextfile", {
              textFileRules: [
                textRule("lossy", "latin1.txt", { selector: "au lait", operation: "replace", value: "noir" }),
              ],
              textFileFormatter: "none",
            }),
            node("overlap", "edittextfile", {
              textFileRules: [
                {
                  id: "overlap",
                  targetMatch: "name",
                  target: "overlap.xml",
                  mode: "xml",
                  selector: "a",
                  operation: "setAttribute",
                  attributeName: "mark",
                  value: "1",
                },
              ],
              textFileFormatter: "none",
            }),
            node("bom", "edittextfile", {
              textFileRules: [
                textRule("bom", "bom_crlf.txt", { selector: "two", operation: "replace", value: "three" }),
              ],
              textFileFormatter: "none",
            }),
            saveNode("save_lossy", "lossy_out"),
            saveNode("save_overlap", "overlap_out"),
            saveNode("save_bom", "bom_out"),
          ],
          [
            edge("packs", "lossy"),
            edge("packs", "overlap"),
            edge("packs", "bom"),
            edge("lossy", "save_lossy"),
            edge("overlap", "save_overlap"),
            edge("bom", "save_bom"),
          ],
        ),
      ],
      nodes: ["edittextfile", "packedfiles", "savechanges"],
      rules: ["E10"],
      bugs: ["B21"],
      acceptedDifferences: ["D-B21"],
      rustExpected: {
        differences: ["D-B21"],
        note: "The non-UTF-8 file is skipped with a warning, so its output pack is empty of it; nested XML matches fail the node instead of corrupting the file.",
        edits: [
          { op: "set", path: "runs/0/nodes/lossy/warnings", value: ["<any>"] },
          { op: "set", path: "runs/0/nodes/lossy/taint", value: "<any>" },
          { op: "set", path: "runs/0/nodes/save_lossy/taint", value: "<any>" },
          { op: "set", path: "runs/0/nodes/overlap", value: { success: false, error: "<any>", taint: "<any>" } },
          { op: "delete", path: "runs/0/nodes/save_overlap" },
          { op: "set", path: "runs/0/success", value: false },
          { op: "set", path: "runs/0/totalExecuted", value: 6 },
          { op: "set", path: "runs/0/successCount", value: 5 },
          { op: "set", path: "runs/0/failureCount", value: 1 },
          {
            op: "set",
            path: "runs/0/executionOrder",
            value: ["packs", "lossy", "overlap", "bom", "save_lossy", "save_bom"],
          },
          { op: "deleteWhere", path: "files", where: { path: "game/whmm_flows/lossy_out.pack" } },
          { op: "deleteWhere", path: "files", where: { path: "game/whmm_flows/overlap_out.pack" } },
        ],
      },
    }),
  ];
};
