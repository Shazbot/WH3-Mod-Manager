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

/** The files of `LUA_FILES` luaparse refuses, in the order the node reports them (the pack's file order). */
const LUA_PARSE_FAILURES = [
  "ambiguous",
  "break_in_function",
  "break_top",
  "empty_statement",
  "escape_bad",
  "goto_stmt",
  "hex_point",
  "label",
  "methods_colons",
  "paren_assign",
  "return_return",
  "unfinished",
  "vararg_bad",
];

/** One Lua file per case: what luaparse (Lua 5.1) accepts and refuses, and which function ranges it hands back. */
const LUA_FILES: Array<{ name: string; text: string | Buffer; selector?: string; operation?: string; value?: string }> =
  [
    { name: "goto_name", text: "local goto = 1\nfunction target() end\n" },
    { name: "goto_stmt", text: "goto foo\nfunction target() end\n" },
    { name: "label", text: "::a::\nfunction target() end\n" },
    { name: "ambiguous", text: "f\n(g)\nfunction target() end\n" },
    { name: "same_line_call", text: "f(g)(h)\nfunction target() end\n" },
    { name: "break_top", text: "break\nfunction target() end\n" },
    { name: "break_in_loop", text: "while x do if y then break end end\nfunction target() end\n" },
    { name: "break_in_function", text: "while x do local f = function() break end end\nfunction target() end\n" },
    { name: "vararg_bad", text: "function f() return ... end\nfunction target() end\n" },
    { name: "vararg_ok", text: "function f(...) return ... end\nfunction target() end\nlocal t = {...}\n" },
    { name: "escape_bad", text: "x = '\\400'\nfunction target() end\n" },
    { name: "escape_ok", text: "x = '\\255\\q\\x'\nfunction target() end\n" },
    { name: "hex_float", text: "x = 0x1p4 + 0xA.8\nfunction target() end\n" },
    { name: "hex_point", text: "x = 0x.8\nfunction target() end\n" },
    { name: "crlf_string", text: 'x = "a\\\r\nb"\r\nfunction target() end\r\n' },
    { name: "paren_assign", text: "(a) = 1\nfunction target() end\n" },
    { name: "paren_index_assign", text: "(a).b = 1\nfunction target() end\n" },
    { name: "return_return", text: "return return\n" },
    { name: "semicolons", text: "x = 1;\nfunction target() end;\n" },
    { name: "empty_statement", text: "x = 1;;\nfunction target() end\n" },
    { name: "unfinished", text: "function target() end\nfunction broken(\n" },
    {
      name: "nested",
      text: "function outer()\n  function target() end\nend\n",
      operation: "insertAfter",
      value: " -- after",
    },
    {
      name: "in_blocks",
      text: "do function target() end end\nwhile x do function target() end end\nrepeat function target() end until y\nfor i = 1, 2 do function target() end end\nfor k in x do function target() end end\n",
      operation: "insertBefore",
      value: "--[[b]] ",
    },
    {
      name: "in_if",
      text: "if x then function target() end elseif y then function target() end else function target() end end\n",
    },
    {
      name: "in_expression",
      text: "local f = function() end\nlocal t = { target = function() end }\nreturn function() end\n",
    },
    {
      name: "methods",
      text: "function a.b:target() end\nfunction a.b.target() end\nlocal function target() end\n",
      selector: "function a.b:target",
    },
    {
      name: "methods_dot",
      text: "function a.b:target() end\nfunction a.b.target() end\n",
      selector: "function a.b.target",
    },
    {
      name: "methods_colons",
      text: "function a.b:target() end\nfunction a:b.c() end\n",
      selector: "function a:b:target",
    },
    { name: "local_function", text: "local function target() return 1 end\n", operation: "delete" },
    {
      name: "nonbmp",
      text: "-- \u{1F600} \u00e9\nfunction target() end\nlocal s = '\u65e5\u672c'\nfunction target() end\n",
      operation: "insertAfter",
      value: "\u{1F600}",
    },
    { name: "bom", text: "\ufeffx = 1\nfunction target() end\n" },
    { name: "shebang", text: "#!/usr/bin/lua\nfunction target() end\n" },
    { name: "overlap_delete", text: "function target() function target() end end\nx = 1\n", operation: "delete" },
    {
      name: "overlap_insert",
      text: "function target() function target() end end\n",
      operation: "insertAfter",
      value: "!",
    },
    {
      name: "selector_literal",
      text: "function a b\nfunction target() end\n",
      selector: "function a b",
      operation: "replace",
      value: "X",
    },
    { name: "selector_spaces", text: "function target() end\n", selector: "function\u00a0 target" },
    { name: "selector_trailing", text: "function target() end\n", selector: "function target " },
    {
      name: "comments",
      text: "--[==[ function target() end ]==]\n-- function target() end\nfunction target() end -- x\n",
    },
    { name: "empty_file", text: "" },
  ];

/** The positional pseudos of cheerio-select, each on its own copy of the selector document. */
const POSITIONAL_SELECTORS = [
  ":first",
  ":last",
  ":eq(1)",
  ":eq(-1)",
  ":gt(0)",
  ":lt(1)",
  ":even",
  ":odd",
  "button:first",
  "button:last",
  "button:eq(1)",
  "button:eq(-1)",
  "button:gt(0)",
  "button:lt(2)",
  "button:even",
  "button:odd",
  "panel button:first",
  "panel > button:last",
  "panel:first button",
  "panel:last > button",
  "panel:first + panel",
  "button:first + label",
  "button:first, label:last",
  "button:not(:first)",
  "button:not(.ok):first",
  "button:first:last",
  "button:eq(x)",
  "button:eq(99)",
  "button:nth(1)",
  "panel:has(button:last)",
];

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
              "Rule targeting 'notes.txt' with selector '[' matched nothing",
              "Rule targeting 'missing.txt' with selector 'x' matched nothing",
              "Rule targeting 'notes.txt' with selector 'no such text' matched nothing",
            ],
          },
          {
            op: "set",
            path: "runs/0/nodes/chained/warnings",
            value: ["Rule targeting 'guarded.txt' with selector '>> ' matched nothing"],
          },
        ],
      },
    }),
    await buildFixture({
      name: "text-files-xml-positional",
      description:
        "Edit Text File XML mode with the positional pseudos of cheerio-select (:first, :last, :eq, :nth, :gt, :lt, :even, :odd): alone (they pick among the top-level elements), after a tag, after combinators, in selector lists, inside :not, chained, and with an index that is not a number. One document copy per rule.",
      packs: {
        "text_mod.pack": POSITIONAL_SELECTORS.map((_, index) =>
          textEntry(`pos\\p${String(index).padStart(2, "0")}.xml`, SEL_DOC),
        ),
      },
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "text_mod.pack" }),
            node("edit", "edittextfile", {
              textFileRules: POSITIONAL_SELECTORS.map((selector, index) => ({
                id: `p${index}`,
                targetMatch: "name",
                target: `p${String(index).padStart(2, "0")}.xml`,
                mode: "xml",
                selector,
                operation: "setAttribute",
                attributeName: "mark",
                value: "1",
                required: true,
              })),
              textFileFormatter: "none",
            }),
            saveNode("save", "xml_positional"),
          ],
          [edge("packs", "edit"), edge("edit", "save")],
        ),
      ],
      nodes: ["edittextfile", "packedfiles", "savechanges"],
      rules: ["E10"],
    }),
    await buildFixture({
      name: "text-files-xml-formatter-edges",
      engineText: [],
      description:
        "Edit Text File XML mode on hazards of the formatters (fast-xml-parser): numbers and booleans in text that are converted and printed back, CDATA turned into text, attributes without a value dropped, DOCTYPE and processing-instruction data dropped, entities, comments with dashes, tabs and CRLF, more than 100 nested elements, a document that is not valid XML, plus a selector that looks like markup and autoIndent on insert/replace fragments.",
      packs: {
        "text_mod.pack": [
          textEntry(
            "fmt\\numbers.xml",
            "<r><n>1.50</n><n>0x1F</n><n> true </n><n>007</n><n>1e5</n><n>-0.0</n><n>.5</n><n>12abc</n></r>",
          ),
          textEntry(
            "fmt\\mixed.xml",
            '<?xml version="1.0"?><!DOCTYPE r><r a b="1" c=\' 2 \'><![CDATA[<c>]]><!-- a -- b --><?pi data?>t &amp; u</r>',
          ),
          textEntry("fmt\\tabs.xml", "<r>\n\t<a>\n\t\t<b>t</b>\n\t</a>\n</r>"),
          textEntry("fmt\\crlf.xml", "<r>\r\n  <a><b>t</b></a>\r\n</r>\r\n"),
          textEntry("fmt\\deep.xml", `${"<a>".repeat(102)}x${"</a>".repeat(102)}`),
          textEntry("fmt\\broken.xml", "<r><a></r>"),
          textEntry("fmt\\doctype.xml", "<!DOCTYPE r [<!ENTITY e 'v'>]><r>&e;</r>"),
          textEntry("fmt\\bad_doctype.xml", "<!DOCTYPE r [<!FOO>]><r/>"),
          textEntry("ind\\insert.xml", "<r>\n  <a/>\n  <b/>\n</r>\n"),
          textEntry("ind\\replace.xml", "<r>\r\n\t<a/>\r\n</r>\r\n"),
          textEntry("ind\\fragment_bad.xml", "<r>\n  <a/>\n</r>\n"),
          textEntry("mk\\markup.xml", "<r><a/><b/></r>"),
        ],
      },
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "text_mod.pack" }),
            ...(["pretty", "compact"] as const).map((kind) =>
              node(kind, "edittextfile", {
                textFileRules: ["numbers", "mixed", "tabs", "crlf", "deep", "broken", "doctype", "bad_doctype"].map(
                  (name) => ({
                    id: `${kind}_${name}`,
                    targetMatch: "path",
                    target: `fmt\\${name}.xml`,
                    mode: "xml",
                    selector: "r",
                    operation: "setAttribute",
                    attributeName: "mark",
                    value: "1",
                    required: true,
                  }),
                ),
                textFileFormatter: `${kind}Xml`,
              }),
            ),
            node("indent", "edittextfile", {
              textFileRules: [
                {
                  id: "i1",
                  targetMatch: "path",
                  target: "ind\\insert.xml",
                  mode: "xml",
                  selector: "a",
                  operation: "insertAfter",
                  value: "<c><d>1.50</d></c>",
                  required: true,
                },
                {
                  id: "i2",
                  targetMatch: "path",
                  target: "ind\\insert.xml",
                  mode: "xml",
                  selector: "b",
                  operation: "insertBefore",
                  value: "<e/>",
                  required: true,
                },
                {
                  id: "i3",
                  targetMatch: "path",
                  target: "ind\\replace.xml",
                  mode: "xml",
                  selector: "a",
                  operation: "replace",
                  value: "\n<x>\n<y/></x>\n",
                  required: true,
                },
                {
                  id: "i4",
                  targetMatch: "path",
                  target: "ind\\fragment_bad.xml",
                  mode: "xml",
                  selector: "a",
                  operation: "insertAfter",
                  value: "<x",
                  required: true,
                },
              ],
              textFileFormatter: "autoIndent",
            }),
            node("markup", "edittextfile", {
              textFileRules: [
                {
                  id: "m1",
                  targetMatch: "path",
                  target: "mk\\markup.xml",
                  mode: "xml",
                  selector: "<c/>",
                  operation: "setAttribute",
                  attributeName: "q",
                  value: "v",
                  required: true,
                },
              ],
              textFileFormatter: "none",
            }),
            saveNode("save_pretty", "fmt_pretty"),
            saveNode("save_compact", "fmt_compact"),
            saveNode("save_indent", "fmt_indent"),
            saveNode("save_markup", "fmt_markup"),
          ],
          [
            edge("packs", "pretty"),
            edge("packs", "compact"),
            edge("packs", "indent"),
            edge("packs", "markup"),
            edge("pretty", "save_pretty"),
            edge("compact", "save_compact"),
            edge("indent", "save_indent"),
            edge("markup", "save_markup"),
          ],
        ),
      ],
      nodes: ["edittextfile", "packedfiles", "savechanges"],
      rules: ["E10"],
    }),
    await buildFixture({
      name: "text-files-lua-acceptance",
      engineText: LUA_PARSE_FAILURES.map((name, index) => ({
        path: `runs/0/nodes/lua/warnings/${index}`,
        prefix: `lua\\${name}.lua could not be parsed as Lua: `,
        source: "luaparse error message",
      })),
      description:
        "Edit Text File, Lua function selector: what luaparse (Lua 5.1) accepts and refuses (goto as a name, goto and labels, a call on the next line, break outside a loop, ... outside a vararg function, decimal escapes, hex floats, parenthesised assignment targets, empty statements, return return), which declarations its body walk reaches (nested, do/while/repeat/for, not if clauses), dotted and method names, UTF-16 ranges with astral text, BOM, shebang, CRLF, overlapping nested deletes and inserts, a selector that is not a function name (literal text). Every rule is required, so a manual run reports the same misses as the TypeScript one.",
      packs: { "text_mod.pack": LUA_FILES.map((file) => textEntry(`lua\\${file.name}.lua`, file.text)) },
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "text_mod.pack" }),
            node("lua", "edittextfile", {
              textFileRules: LUA_FILES.map((file) =>
                textRule(`l_${file.name}`, `${file.name}.lua`, {
                  mode: "lua",
                  selector: file.selector ?? "function target",
                  operation: file.operation ?? "replace",
                  value: file.value ?? "-- replaced",
                  required: true,
                }),
              ),
              textFileFormatter: "none",
            }),
            saveNode("save", "lua_acceptance"),
          ],
          [edge("packs", "lua"), edge("lua", "save")],
        ),
      ],
      nodes: ["edittextfile", "packedfiles", "savechanges"],
      rules: ["E10"],
    }),
    await buildFixture({
      name: "text-files-lossy-text",
      description:
        "Edit Text File on a file that is not valid UTF-8 (decoded lossily and rewritten with U+FFFD today; Rust skips it with a warning, leaving it untouched: D-B21), and a BOM and CRLF file edited by text rules (both kept). The XML half of D-B21 (overlapping matches) is in text-files-lossy-and-overlap.",
      packs: {
        "text_mod.pack": [
          textEntry(
            "bad\\latin1.txt",
            Buffer.concat([Buffer.from("caf"), Buffer.from([0xe9]), Buffer.from(" au lait\n")]),
          ),
          textEntry("ok\\plain.txt", "au lait\n"),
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
                textRule("lossy", "latin1.txt", {
                  selector: "au lait",
                  operation: "replace",
                  value: "noir",
                  required: true,
                }),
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
            saveNode("save_bom", "bom_out"),
          ],
          [edge("packs", "lossy"), edge("packs", "bom"), edge("lossy", "save_lossy"), edge("bom", "save_bom")],
        ),
      ],
      nodes: ["edittextfile", "packedfiles", "savechanges"],
      rules: ["E10"],
      bugs: ["B21"],
      acceptedDifferences: ["D-B21"],
      rustExpected: {
        differences: ["D-B21"],
        note: "The non-UTF-8 file is skipped with a warning and left untouched, so the Save Changes behind it has nothing to write and no pack appears.",
        edits: [
          { op: "set", path: "runs/0/nodes/lossy/warnings", value: ["<any>"] },
          { op: "deleteWhere", path: "files", where: { path: "game/whmm_flows/lossy_out.pack" } },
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
