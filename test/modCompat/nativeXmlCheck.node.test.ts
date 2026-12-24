// The native XML check (`checkXmlFiles`, the Rust port of fast-xml-parser 4.5.7's validator and value extraction) on a
// handwritten corpus, every BMP code unit in whitespace and name positions and 3000 seeded mutations.
// S1b-3b: the expected results are frozen in test/fixtures/xmlCheckNativeGolden.json (sha256 of each native result,
// per case for the handwritten corpus and per block for the sweeps). They were produced by the native check and, when
// frozen, were identical to fast-xml-parser 4.5.7 on every input except the intentional difference below (the
// retired JS reference `computeXmlCheckJs` is gone). Inputs mentioning `hasOwnProperty` or assigning `__proto__`
// differ from fast-xml-parser by design (S1b-3a): there the golden is the native value and the explicit test below
// pins the answers.
import { freezeRustFiles } from "../helpers/rustGoldenInputs";
import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vitest";
import { getNativeBinding } from "../../src/native/loader";
import type { NativeXmlCheckResult } from "../../src/native/loader";
import { blockHashes, verdictCounts } from "../helpers/compatGolden";

type XmlCheckKind = "vmd" | "wsmodel" | "material" | "xml";
type XmlCheckResult = NativeXmlCheckResult;

interface BlockGolden {
  items: number;
  blockSize: number;
  verdicts: { values: number; error: number; none: number };
  hashes: string[];
}
const golden = JSON.parse(
  fs.readFileSync(path.resolve(__dirname, "../fixtures/xmlCheckNativeGolden.json"), "utf8"),
) as { hand: BlockGolden & { cases: number; kinds: string[] }; bmp: BlockGolden; mutations: BlockGolden };

const KINDS: XmlCheckKind[] = ["vmd", "wsmodel", "material", "xml"];

const hdr = '<?xml version="1.0" encoding="UTF-8"?>\n';
const vmdSample = `${hdr}<VARIANT_MESH_DEFINITION>\n\t<SLOT name="head">\n\t\t<VARIANT_MESH model="variantmeshes/a/head_01.rigid_model_v2" definition = 'x/y.variantmeshdefinition'/>\n\t\t<VARIANT_MESH model="b.rigid_model_v2"/>\n\t</SLOT>\n</VARIANT_MESH_DEFINITION>\n`;
const wsSample = `${hdr}<model>\n  <geometry>\n    variantmeshes/a/g.rigid_model_v2\n  </geometry>\n  <material>materials/m1.xml.material</material>\n  <part name="p"><material>m2.xml.material</material></part>\n</model>\n`;
const matSample = `${hdr}<material>\n  <shader>shaders/s.xml</shader>\n  <textures>\n    <source>tex/a_diffuse.dds</source>\n    <source>commontextures/default_black.dds</source>\n    <source>x/test_mask.dds</source>\n    <source>MASK_PATH</source>\n  </textures>\n</material>\n`;
const xmlSample = `<root a="1" b='2'>\n  <child x="y">text &amp; more</child>\n  <!-- c -->\n  <![CDATA[ raw <data> ]]>\n  <empty/>\n</root>`;

const hand: string[] = [
  // valid
  "<a/>",
  "<a></a>",
  "<a>x</a>",
  hdr + "<a/>",
  "\ufeff<a/>",
  "\ufeff" + hdr + "<a>x</a>",
  "<a>\r\n\t x \r\n</a>",
  "<a b='1' c=\"2\"/>",
  "<a  b = \"1\"\n c\t=\t'2' />",
  "<a><b/><c/></a>",
  "<a><b>1</b><b>2</b></a>",
  vmdSample,
  wsSample,
  matSample,
  xmlSample,
  // boolean attributes (fall through to allowBoolean)
  "<a b/>",
  "<a b c='1'/>",
  "<model b><material>m.xml</material></model>",
  '<v><x model="a" flag/></v>',
  "<a b></a>",
  // multiple roots
  "<a></a><b></b>",
  "<a/><b/>",
  "<a></a><b/>",
  "<a></a>\n<!-- c -->\n<?pi x?>\n<b></b>",
  "<a></a>text",
  "<a/>text<b/>",
  // unclosed and mismatched
  "<a>",
  "<a><b>",
  "<a><b></a>",
  "<a></b>",
  "</a>",
  "<a></a></a>",
  "<a><b></b>",
  "<a></a",
  "<a></ a>",
  "<a></a x='1'>",
  "<a><b></c></a>",
  "<a>\r\n\t<b></c></a>",
  "<a><b><c></b></c></a>",
  // bad names and attributes
  "<1a/>",
  "< a/>",
  "<>",
  "<a b=1/>",
  "<a b=/>",
  '<a b="1"c="2"/>',
  '<a b="1" b="2"/>',
  '<a b="x/>',
  "<a 1b='1'/>",
  "<a b='1' c/>",
  '<a ="1"/>',
  '<a b="1" ="2"/>',
  '<a b = = "1"/>',
  '<a "b"="1"/>',
  '<a b="1" b="2" b/>',
  "<a b c b/>",
  '<a hasOwnProperty="1" b="2"/>',
  '<a hasOwnProperty="1"/>',
  '<a __proto__="1" __proto__="2"/>',
  '<a constructor="1" constructor="2"/>',
  '<a toString="1" b="2"/>',
  "<a:b c:d='1'/>",
  "<a-b.c _d='1'/>",
  "<a\u00b7/>",
  "<a\u00b7b/>",
  "<\u00b7a/>",
  "<a\u3000b='1'/>",
  // entities
  "<a>&amp;&lt;&gt;&quot;&apos;</a>",
  "<a>&#65;&#x41;&#x3e;&#x3E;&#X41;</a>",
  "<a>&;</a>",
  "<a>&#;</a>",
  "<a>&#x;</a>",
  "<a>&#xZZ;</a>",
  "<a>&abc</a>",
  "<a/>&abc",
  "<a>&abcdefghijklmnopqrstuvwxyz;</a>",
  "<a>&a b;</a>",
  "<a>&",
  "<a/>&",
  "<a>&#12</a>",
  "<a>&#x1F</a>",
  '<a b="&amp;&lt;&#39;&#x27;&quot;"/>',
  '<a b="&bogus; &"/>',
  '<!DOCTYPE a [<!ENTITY e "val">]><a><material>&e;</material><shader>&e;&e;</shader></a>',
  '<!DOCTYPE a [<!ENTITY e "x/y"><!ENTITY f "a&#38;b"><!ENTITY g "&e;">]><a model="&e;"><material>&e;&f;&g;&amp;e;</material><geometry>&lt;&e;</geometry></a>',
  '<!DOCTYPE a [<!ENTITY e "[$$$1$`$\'$<>]">]><a><material>X&e;Y</material></a>',
  '<!DOCTYPE a [<!ENTITY e "1"><!ENTITY e "2">]><a><material>&e;</material></a>',
  '<!DOCTYPE a [<!ENTITY a.b "dot"><!ENTITY a-b "dash">]><a><material>&a.b;&a-b;&aXb;</material></a>',
  '<!DOCTYPE a [<!ENTITY e SYSTEM "file">]><a/>',
  '<!DOCTYPE a [<!ENTITY e \u017fYSTEM "file">]><a/>',
  '<!DOCTYPE a [<!ENTITY e %x "v">]><a/>',
  '<!DOCTYPE a [<!ENTITY e "v">]><a/>',
  '<!DOCTYPE a [<!ENTITY 1e "v">]><a/>',
  "<!DOCTYPE a [<!ENTITY e v>]><a/>",
  '<!DOCTYPE a [<!ENTITY e "v>]><a/>',
  '<!DOCTYPE a [<!ELEMENT a EMPTY><!ATTLIST a x CDATA #IMPLIED><!NOTATION n PUBLIC "p" "s">]><a><material>m</material></a>',
  "<!DOCTYPE a [<!ELEMENT a (b,c)>]><a/>",
  "<!DOCTYPE a [<!ELEMENT a ANY>]><a/>",
  "<!DOCTYPE a [<!ELEMENT a (b>]><a/>",
  "<!DOCTYPE a [<!ELEMENT a BAD>]><a/>",
  '<!DOCTYPE a [<!NOTATION n SYSTEM "">]><a/>',
  '<!DOCTYPE a [<!NOTATION n FOO "x">]><a/>',
  '<!DOCTYPE a [<!NOTATION n PUBLIC "p">]><a/>',
  '<!DOCTYPE a [<!-- c <!ENTITY e "v"> -->]><a><material>&e;</material></a>',
  "<!DOCTYPE a [<!BOGUS>]><a/>",
  '<!DOCTYPE a [<!ENTITY e "v">',
  "<!DOCTYPE a><a/>",
  '<!DOCTYPE a [ <!ENTITY e "' + "x".repeat(10000) + '"> ]><a><material>&e;</material></a>',
  '<!DOCTYPE a [ <!ENTITY e "' + "x".repeat(10001) + '"> ]><a><material>&e;</material></a>',
  '<!DOCTYPE a [<!ENTITY e "' + "y".repeat(5000) + '">]><a><material>' + "&e;".repeat(21) + "</material></a>",
  "<!DOCTYPEa><a/>",
  "<!DOCTYP a><a/>",
  "<!Dx><a/>",
  "<!foo><a/>",
  "<!><a/>",
  "<a><!foo></a>",
  // CDATA, comments, PIs
  "<a><![CDATA[ x <b> ]]></a>",
  "<a><![CDATA[]]></a>",
  "<a><![CDATA[ unterminated</a>",
  "<a><material><![CDATA[ m & n ]]></material></a>",
  "<a><geometry>x<![CDATA[ y ]]>z</geometry></a>",
  "<a><![CDATA]]></a>",
  "<a><![x]]></a>",
  "<a><![]]></a>",
  "<![CDATA[x]]><a/>",
  "<a><!-- unterminated </a>",
  "<a><!-- <material>no</material> --><material>yes</material></a>",
  "<a><!---></a>",
  "<a><!----></a>",
  "<!-- c --><a/>",
  "<a><?pi data?></a>",
  "<a><?pi model=\"p\" definition='q'?></a>",
  '<?pi model="p"?><a model="m"/>',
  "<a><?pi unterminated</a>",
  "<a><?></a>",
  hdr + hdr + "<a/>",
  "\n" + hdr + "<a/>",
  "  <?xml version='1.0'?><a/>",
  "<?xml?><a/>",
  "<a/><?xml version='1.0'?>",
  "<a><?xml x?></a>",
  // whitespace, values
  "<a><material>  padded  </material></a>",
  "<a><material>\n\tmulti\n\tline\r\n</material></a>",
  "<a><material>\u00a0nb\u00a0</material></a>",
  "<a><material>\ufefftrim\ufeff</material></a>",
  "<a><material>&#32;x&#32;</material></a>",
  "<a><material> </material></a>",
  "<a><material></material></a>",
  "<a><material/></a>",
  '<a model="  spaced  " definition=" "/>',
  "<a model=\"\" definition=''/>",
  '<a model="x" model="y"/>',
  "<a model='a\"b'/>",
  '<a model="a\tb\nc"/>',
  '<a\tmodel="t"/>',
  '<a\nmodel="n"/>',
  "<a><shader>commontextures/default_black.dds</shader><source>MASK_PATH</source><source>commontextures\\default_black.dds</source><source>a/test_mask.dds</source><source>test_mask.dds.x</source><source>Test_Mask.dds</source></a>",
  "<a><shader> MASK_PATH </shader><source>x</source><source>y</source></a>",
  // non-ascii, astral, lone surrogates
  "<a><material>m\u00e9\u4e2d\ud83d\ude00.xml</material></a>",
  "<\u00e9\u4e2d model='\ud83d\ude00'/>",
  "<a><material>lone\ud800</material></a>",
  "<a><material>\udc00lone</material></a>",
  "<a><material>x\ud83d</material><geometry>\ude00y</geometry></a>",
  '<a model="\ud800"/>',
  "<a\ud800/>",
  "<\ud83d\ude00/>",
  "<a \ud800='1'/>",
  "<a>\ud800</a>",
  "<a b='\ud800\ud800'/>",
  "\ud800<a/>",
  "<a/>\ud800",
  "<a></\ud800a>",
  "<a><b></b\ud800></a>",
  "<!-- \ud800 --><a/>",
  "<a><![CDATA[\ud800]]></a>",
  "<a>\u2028<material>\u2029x\u2028</material></a>",
  // deep nesting
  "<a>".repeat(101) + "</a>".repeat(101),
  "<a>".repeat(102) + "</a>".repeat(102),
  "<a>".repeat(150),
  // hasOwnProperty / prototype names as tags
  "<a><hasOwnProperty/><x/></a>",
  "<a><hasOwnProperty/><toString/></a>",
  "<a><hasOwnProperty/><hasOwnProperty/></a>",
  "<a><__proto__/><__proto__/></a>",
  "<a><constructor/><constructor/></a>",
  "<hasOwnProperty/>",
  "<a><hasOwnProperty>x</hasOwnProperty><b/><hasOwnProperty/></a>",
  "<a><b><hasOwnProperty/><valueOf/></b></a>",
  "<a><material>1</material><material>2</material><hasOwnProperty/><material>3</material></a>",
  // tricky structure
  "<a b='>'/>",
  "<a b='<'>x</a>",
  "<a b='1' />",
  "<a/ >",
  "<a/>>",
  "<a>>",
  "<a><</a>",
  "<a><b",
  '<a b="1" ',
  "<a >",
  "<a\v>",
  "<a\f/>",
  "<a>text<b>more</b>tail</a>",
  "<a>  </a>",
  "  \n  ",
  "text",
  "\ufeff",
  "\ufeff\ufeff<a/>",
  "<a/>\ufeff",
  "<a>\ufeff</a>",
  "<a/>  \r\n\t ",
  "<a/>\u00a0",
  "<a>\r</a>",
  "<a>\r\r\n\n</a>",
  "x\r\n<a/>",
  "\r\n\r\n<1/>",
  "<a>\n\n</b>",
  "<a>\r\n</b>",
  "<a>\r</b>",
];

/** The corpus as hex of its UTF-16 code units: it holds lone surrogates. */
const units = (text: string) =>
  Array.from({ length: text.length }, (_, i) => text.charCodeAt(i).toString(16).padStart(4, "0")).join("");

describe("the inputs of the Rust replay", () => {
  it("are frozen as built here", () => {
    const samples = [vmdSample, wsSample, matSample, xmlSample];
    freezeRustFiles("xmlCheck", {}, { hand: hand.map(units), samples: samples.map(units) }, "no root");
  });
});

const mutateSeed = (seed: number) => {
  let s = seed >>> 0;
  return () => {
    s = (s + 0x6d2b79f5) >>> 0;
    let t = s;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
};

const SPECIAL = ["<", ">", "&", '"', "'", "=", "/", "!", "?", "-", "[", "]", ";", "#", " ", "\n", "\ud800", "\u00a0"];

const mutate = (text: string, rnd: () => number): string => {
  const pick = <T>(xs: T[]) => xs[Math.floor(rnd() * xs.length)];
  let out = text;
  const rounds = 1 + Math.floor(rnd() * 3);
  for (let r = 0; r < rounds; r++) {
    const at = Math.floor(rnd() * (out.length + 1));
    switch (Math.floor(rnd() * 6)) {
      case 0:
        out = out.slice(0, at) + pick(SPECIAL) + out.slice(at);
        break;
      case 1:
        out = out.slice(0, at) + out.slice(at + 1 + Math.floor(rnd() * 3));
        break;
      case 2:
        out = out.slice(0, at);
        break;
      case 3: {
        const len = 1 + Math.floor(rnd() * 20);
        out = out.slice(0, at) + out.slice(at, at + len) + out.slice(at);
        break;
      }
      case 4: {
        const ch = out[at];
        if (ch !== undefined)
          out = out.slice(0, at) + (ch === ch.toUpperCase() ? ch.toLowerCase() : ch.toUpperCase()) + out.slice(at + 1);
        break;
      }
      default:
        out =
          out.slice(0, at) +
          pick([
            "&amp;",
            "&lt;",
            "&#x41;",
            "<!--",
            "-->",
            "<![CDATA[",
            "]]>",
            "<?x",
            "?>",
            "<!DOCTYPE a [",
            "]>",
            '<!ENTITY e "v">',
          ]) +
          out.slice(at);
    }
  }
  return out;
};

const binding = getNativeBinding();

const runNative = (items: { kind: XmlCheckKind; text: string }[]): XmlCheckResult[] =>
  binding!.checkXmlFiles(items) as XmlCheckResult[];

/** Blocks whose results differ from the golden, each named by its first input. */
const goldenMismatches = (items: { kind: XmlCheckKind; text: string }[], expected: BlockGolden) => {
  const native = runNative(items);
  expect(native.length).toBe(expected.items);
  expect(verdictCounts(native)).toEqual(expected.verdicts);
  const actual = blockHashes(native, expected.blockSize);
  expect(actual.length).toBe(expected.hashes.length);
  const mismatches: string[] = [];
  expected.hashes.forEach((hash, block) => {
    if (actual[block] === hash) return;
    const first = items[block * expected.blockSize];
    mismatches.push(`block ${block} (first input ${first.kind} ${JSON.stringify(first.text.slice(0, 100))})`);
  });
  return mismatches;
};

describe.skipIf(!binding)("native checkXmlFiles matches the frozen fast-xml-parser 4.5.7 results", () => {
  it("handwritten corpus under every kind", () => {
    const items = hand.flatMap((text) => KINDS.map((kind) => ({ kind, text })));
    expect(hand.length).toBe(golden.hand.cases);
    expect(KINDS).toEqual(golden.hand.kinds);
    expect(goldenMismatches(items, golden.hand)).toEqual([]);
    expect(hand.length).toBeGreaterThan(150);
  });

  it("reports the expected verdicts for anchor cases", () => {
    const [a, b, c, d] = runNative([
      { kind: "xml", text: "<a>" },
      { kind: "wsmodel", text: wsSample },
      { kind: "xml", text: "<a></a><b></b>" },
      { kind: "xml", text: "" },
    ]);
    expect(a.error).toMatchObject({ msg: "Unclosed tag 'a'.", line: 1, col: 1 });
    expect(b.values).toEqual(["variantmeshes/a/g.rigid_model_v2", "materials/m1.xml.material", "m2.xml.material"]);
    expect(c).toEqual({});
    expect(d.error?.msg).toBe("Start tag expected.");
    expect(d.error?.col).toBeUndefined();
  });

  it("treats hasOwnProperty and __proto__ as ordinary names (S1b-3a: no fallback, intentional difference)", () => {
    const cases: { kind: XmlCheckKind; text: string }[] = [
      { kind: "xml", text: '<a hasOwnProperty="1" b="2"/>' },
      { kind: "xml", text: '<a hasOwnProperty="1" hasOwnProperty="2"/>' },
      { kind: "xml", text: '<a __proto__="1" __proto__="2"/>' },
      { kind: "wsmodel", text: "<m><hasOwnProperty/><material>a.xml.material</material><toString/></m>" },
      { kind: "vmd", text: '<v hasOwnProperty="x"><m model="a.rigid" definition="b.def"/></v>' },
    ];
    const native = runNative(cases);
    // fast-xml-parser 4.5.7 (checked when the JS reference was retired): the validator throws a TypeError on any
    // attribute after `hasOwnProperty` (cases 0 and 1), `compress` throws on the tag sibling (case 3, no values), and
    // `__proto__` is never reported as repeated (case 2: no verdict at all).
    // Native: ordinary names, so the real verdict (and the values) come back, and no `fallback` field exists.
    expect(native[0]).toEqual({});
    expect(native[1].error?.msg).toBe("Attribute 'hasOwnProperty' is repeated.");
    expect(native[2].error?.msg).toBe("Attribute '__proto__' is repeated.");
    expect(native[3].values).toEqual(["a.xml.material"]);
    expect(native[4].values).toEqual(["a.rigid", "b.def"]);
    for (const r of native) expect("fallback" in r).toBe(false);
  });

  it("keeps lone surrogates in values and messages", () => {
    const [v, e] = runNative([
      { kind: "wsmodel", text: "<a><material>x\ud800y</material></a>" },
      { kind: "xml", text: "<a\udc00/>" },
    ]);
    expect(v.values).toEqual(["x\ud800y"]);
    expect(e.error?.msg).toBe("Tag 'a\udc00' is an invalid name.");
  });

  it("matches the golden on every BMP code unit in whitespace and name positions", () => {
    const items: { kind: XmlCheckKind; text: string }[] = [];
    for (let u = 0; u < 0x10000; u++) {
      const c = String.fromCharCode(u);
      items.push({ kind: "wsmodel", text: `<a${c}b/>` });
      items.push({ kind: "wsmodel", text: `<a><material>${c}x${c}</material></a>` });
      items.push({ kind: "vmd", text: `<a${c}model="${c}v${c}" ${c}definition='d'/>` });
      items.push({ kind: "xml", text: `${c}<a>${c}</a>${c}` });
      items.push({ kind: "xml", text: `<a b=${c}"1"${c}c${c}=${c}'2'/>` });
    }
    expect(goldenMismatches(items, golden.bmp)).toEqual([]);
  }, 60_000);

  it("matches the golden on 3000 seeded mutations of valid samples", () => {
    const samples: [XmlCheckKind, string][] = [
      ["vmd", vmdSample],
      ["wsmodel", wsSample],
      ["material", matSample],
      ["xml", xmlSample],
    ];
    const rnd = mutateSeed(0xc0ffee);
    const items: { kind: XmlCheckKind; text: string }[] = [];
    for (let i = 0; i < 3000; i++) {
      const [kind, text] = samples[i % samples.length];
      items.push({ kind, text: mutate(text, rnd) });
    }
    expect(goldenMismatches(items, golden.mutations)).toEqual([]);
    // the mutations must exercise every verdict, not just one
    const native = runNative(items);
    expect(native.filter((r) => r.values).length).toBeGreaterThan(100);
    expect(native.filter((r) => r.error).length).toBeGreaterThan(500);
    expect(native.filter((r) => !r.values && !r.error).length).toBeGreaterThan(50);
  });
});
