// Handwritten Lua 5.2 syntax cases: luaparse 5.2 (current TS check) vs the Rust full_moon checker (S1a).
// Only verdicts are compared (messages differ by design). Divergences the user has not decided on yet are
// listed in KNOWN_DIVERGENCE: each must still diverge (so a fix or a library change shows up here).
import { describe, expect, it } from "vitest";
import * as parser from "luaparse";
import { getNativeBinding } from "../../src/native/loader";

const binding = getNativeBinding();

const luaparseOk = (text: string) => {
  try {
    parser.parse(text, { luaVersion: "5.2" });
    return true;
  } catch {
    return false;
  }
};

interface Case {
  name: string;
  text: string;
  /** What real Lua 5.2 does (documentation only). */
  lua52: "valid" | "invalid";
}

const valid = (name: string, text: string): Case => ({ name, text, lua52: "valid" });
const invalid = (name: string, text: string): Case => ({ name, text, lua52: "invalid" });

const CASES: Case[] = [
  valid("empty", ""),
  valid("only comment", "-- nothing"),
  valid("shebang", "#!/usr/bin/lua\nprint(1)"),
  valid("goto and label", "do goto done end ::done:: print(1)"),
  valid("goto continue in loop", "for i=1,3 do if i==2 then goto continue end print(i) ::continue:: end"),
  valid("long string levels", "x = [==[ a ]] b ]=] c ]==]"),
  valid("long comment levels", "--[==[ a ]] ]=] ]==] x = 1"),
  valid("long string first newline", "x = [[\nabc]]"),
  valid("decimal escapes", 'x = "\\65\\066\\0067\\255"'),
  valid("hex escape \\x", 'x = "\\x41\\x4a"'),
  valid("\\z escape", 'x = "a\\z   \n   b"'),
  valid("escaped newline", 'x = "a\\\nb"'),
  valid("simple escapes", "x = '\\a\\b\\f\\n\\r\\t\\v\\\\\\\"\\''"),
  valid("numeric formats", "x = {1, 1.5, .5, 5., 1e3, 1E-3, 0x10, 0XaF, 0xA.8p0, 3e+2, 0x1p4, 1e+10}"),
  valid("hex float", "x = 0x1.8p3"),
  valid("hex float without integer digits", "x = 0x.8p1"),
  valid("local function and dotted function names", "local function f() end function a.b.c:d() end"),
  valid("comment directly after operator", "x = 1 + -- c\n 2"),
  valid("string with CRLF escape", 'x = "a\\\r\nb"'),
  valid("length and not operators", "x = #t + (not a and 1 or 2)"),
  valid("label at end of block", "do goto e ::e:: end"),
  valid("same label in separate functions", "function f() ::a:: end function g() ::a:: end"),
  invalid("two dots in number", "x = 1.2.3"),
  invalid("number glued to name", "x = 0x1g"),
  invalid("exponent without digits", "x = 1e"),
  invalid("operator at eof", "x = 1 +"),
  invalid("mismatched long bracket levels", "x = [=[ abc ]]"),
  invalid("unfinished table", "x = { 1, 2"),
  invalid("local function without name", "local function () end"),
  invalid("repeat without until", "repeat x = 1"),
  valid("varargs", "local function f(...) local a, b = ... return select('#', ...), ... end"),
  valid("method calls and call sugar", "o:m(1):n'x'{y}\"z\"[[w]]"),
  valid("operator precedence oddities", "x = -2 ^ -3 .. not a == b and c or d ~= e"),
  valid("right-assoc concat and pow", "x = a .. b .. c ^ d ^ e"),
  valid("semicolons", ";;; local a = 1; ; return;"),
  valid("return in block end", "function f() return 1, 2 end"),
  valid("nested functions", "local f = function() return function() return function() end end end"),
  valid("repeat until scope", "repeat local a = 1 until a == 1"),
  valid("numeric for with step", "for i = 10, 1, -1 do end for k, v in pairs(t) do end"),
  valid("table constructors", "t = { [1] = 2, x = 3, 4; 5, f(), ... }"),
  valid("comment at eof without newline", "x = 1 -- end"),
  valid("CRLF line endings", "x = 1\r\ny = 2\r\n"),
  valid("lone CR line endings", "x = 1\ry = 2\r"),
  valid("unicode in identifiers-free strings", 'x = "héllo \u{1F600}"'),
  valid("UTF-8 BOM", "\uFEFFprint(1)"),
  valid("break not last statement (5.2)", "while true do break print(1) end"),
  invalid("unclosed string", "x = 'abc"),
  invalid("unclosed string at newline", "x = 'abc\ny = 1"),
  invalid("unclosed long string", "x = [[abc"),
  invalid("unclosed long comment", "--[[ abc"),
  invalid("missing end", "function f() if x then"),
  invalid("extra end", "end"),
  invalid("bad token $", "x = 1 $ 2"),
  invalid("bad token ?", "x = a ? b"),
  invalid("assignment to call", "f() = 1"),
  invalid("missing then", "if x print(1) end"),
  invalid("double equals assignment", "x == 1"),
  invalid("return not last", "return 1 print(2)"),
  invalid("duplicate label", "::a:: ::a::"),
  invalid("goto without label", "goto nowhere"),
  invalid("unclosed paren", "print((1)"),
  invalid("malformed number", "x = 3x"),
  invalid("malformed hex", "x = 0x"),
  invalid("invalid escape \\s", 'x = "ui\\skins"'),
  invalid("decimal escape too large", 'x = "\\256"'),
  invalid("bad \\x escape", 'x = "\\xZZ"'),
  invalid("5.3 integer division", "x = 7 // 2"),
  invalid("5.3 bitwise and", "x = a & b"),
  invalid("5.3 bitwise or", "x = a | b"),
  invalid("5.3 shifts", "x = a << 2"),
  invalid("5.3 bitwise not", "x = ~a"),
  invalid("5.3 bitwise xor", "x = a ~ b"),
  invalid("5.3 \\u{} escape", 'x = "\\u{48}"'),
  invalid("5.4 <const>", "local x <const> = 1"),
  invalid("5.4 <close>", "local x <close> = nil"),
  invalid("goto as identifier", "goto = 1"),
  invalid("keyword as name", "local end = 1"),
  invalid("label at invalid place", "x = ::a::"),
  invalid("method def on non-name", "function a.b:c.d() end"),
  invalid("stray bracket", "x = ]"),
  invalid("break outside loop is checked later", "break x"),
];

/** Divergences between luaparse 5.2 and the Rust checker that have not been decided yet. Keep reasons short. */
const KNOWN_DIVERGENCE: Record<string, string> = {
  "hex float without integer digits":
    "luaparse bug: rejects 0x.8p1 ('malformed number'); real Lua and full_moon accept",
  semicolons: "full_moon rejects consecutive ';' (Lua 5.1 grammar); Lua 5.2 and luaparse allow empty statements",
  "break not last statement (5.2)":
    "full_moon requires break to be last in a block (5.1); Lua 5.2 and luaparse allow it mid-block",
  "duplicate label": "luaparse checks label uniqueness; full_moon has no goto/label semantic checks",
  "goto without label": "luaparse checks that a goto sees its label; full_moon has no goto/label semantic checks",
};

describe.skipIf(!binding)("Rust Lua check verdicts equal luaparse 5.2", () => {
  const verdicts = binding ? binding.checkLuaFiles(CASES.map((c) => c.text)) : [];

  it("returns one result per input, in order", () => {
    expect(verdicts).toHaveLength(CASES.length);
  });

  for (const [i, c] of CASES.entries()) {
    it(c.name, () => {
      const lp = luaparseOk(c.text);
      const rs = verdicts[i].ok;
      if (c.name in KNOWN_DIVERGENCE) {
        expect(
          rs,
          `known divergence went away (${KNOWN_DIVERGENCE[c.name]}): remove it from KNOWN_DIVERGENCE`,
        ).not.toBe(lp);
      } else {
        expect({ luaparse: lp, rust: rs }).toEqual({ luaparse: rs, rust: rs });
      }
    });
  }

  it("reports luaparse-style positions for an error", () => {
    const [r] = binding!.checkLuaFiles(["x = 1\ny = 2 $"]);
    expect(r).toMatchObject({ ok: false, line: 2 });
    expect((r as { message: string }).message).toContain("$");
  });

  it("survives pathologically deep input without aborting the process", () => {
    const texts = ["x = " + "(".repeat(300_000) + "1", "x = " + "not ".repeat(1_000_000) + "1", "do ".repeat(200_000)];
    const out = binding!.checkLuaFiles(texts);
    expect(out).toHaveLength(3);
    for (const r of out) expect(r.ok).toBe(false);
  });
});
