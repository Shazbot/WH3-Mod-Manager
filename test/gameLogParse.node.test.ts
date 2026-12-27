import { describe, expect, it } from "vitest";

import {
  ALL_TAGS,
  OTHER_TAG,
  compileQuery,
  countTags,
  errorStartLines,
  filterLines,
  findScriptErrors,
  isCompileError,
  isErrorLine,
  isTagShown,
  parseLine,
  soloTag,
  stripPrefix,
  toggleTag,
} from "../src/gameLog/parse";

const prefixed = "[out] <150.8s>     \t\tdoing a thing";

describe("game log parsing", () => {
  it("parses tag, time and body, keeping the script's TABs", () => {
    expect(parseLine(prefixed)).toEqual({ tag: "out", time: "150.8", body: "\t\tdoing a thing" });
    expect(parseLine("****")).toEqual({ body: "****" });
  });

  it("strips the prefix per mode and keeps leading TABs", () => {
    expect(stripPrefix(prefixed, "full")).toBe(prefixed);
    expect(stripPrefix(prefixed, "hideTagAndTimestamp")).toBe("\t\tdoing a thing");
    expect(stripPrefix(prefixed, "hideTimestamp")).toBe("[out] \t\tdoing a thing");
    expect(stripPrefix("creating logfile", "hideTagAndTimestamp")).toBe("creating logfile");
  });

  it("counts unprefixed lines under (other)", () => {
    const counts = countTags([prefixed, "[ui] <1.0s>    x", "", "****"]);
    expect(counts.get("out")).toBe(1);
    expect(counts.get("ui")).toBe(1);
    expect(counts.get(OTHER_TAG)).toBe(2);
  });

  it("flags script errors but not precondition noise", () => {
    expect(isErrorLine("SCRIPT ERROR: bad")).toBe(true);
    expect(isErrorLine("foo.lua:12: attempt to index a nil value")).toBe(true);
    expect(isErrorLine("[out] <1.0s>    precondition check failed")).toBe(false);
    expect(isErrorLine("pj_error_wrapping")).toBe(false);
  });

  it("reports an invalid regex instead of throwing", () => {
    const compiled = compileQuery("(", { isRegex: true, caseSensitive: false });
    expect(isCompileError(compiled)).toBe(true);
    expect(compileQuery("", { isRegex: true, caseSensitive: false })).toBeUndefined();
    expect(compileQuery("a.b", { isRegex: false, caseSensitive: false })).toEqual(/a\.b/i);
  });

  it("filters with include, exclude, hidden tags and merged context", () => {
    const lines = ["a", "b match", "c", "d", "e", "f", "g match", "h", "i match", "j", "k", "l"];
    const indexes = (rows: ReturnType<typeof filterLines>) =>
      rows.map((row) => (row.kind === "line" ? row.index : "|"));

    expect(indexes(filterLines(lines, { include: /match/ }))).toEqual([1, "|", 6, "|", 8]);
    expect(indexes(filterLines(lines, { include: /match/, context: 1 }))).toEqual([0, 1, 2, "|", 5, 6, 7, 8, 9]);
    expect(indexes(filterLines(lines, { include: /match/, exclude: /^h$/, context: 1 }))).toEqual([
      0,
      1,
      2,
      "|",
      5,
      6,
      8,
      9,
    ]);
    expect(
      filterLines(["[ui] <1s>    a", "[out] <1s>    b", "c"], {
        tagFilter: { mode: "hide", tags: new Set(["ui", OTHER_TAG]) },
      }),
    ).toEqual([{ kind: "line", index: 1 }]);
  });
});

const scriptError = (message: string) => [
  "********************",
  "SCRIPT ERROR, timestamp <144.9s>",
  `ERROR: ${message}`,
  "",
  "",
  "stack traceback:",
  "\t[string \"script\\_lib\\lib_core.lua\"]:250: in function 'get_ui_root'",
  "********************",
];

describe("errorStartLines", () => {
  it("marks separate error lines that are far apart", () => {
    const filler = Array.from({ length: 10 }, () => "fine");
    expect(errorStartLines(["attempt to index a nil value", ...filler, "foo.lua:12: oops"])).toEqual([0, 11]);
  });

  it("ignores lines without errors", () => {
    expect(errorStartLines(["[ui] <1.0s> hello", "no interventions so we won't attempt to start any"])).toEqual([]);
  });

  it("marks only the SCRIPT ERROR line of each error", () => {
    expect(errorStartLines(["ok", ...scriptError("a"), ...scriptError("b")])).toEqual([2, 10]);
  });
});

describe("tag filter", () => {
  const shown = (filter: ReturnType<typeof soloTag>) => ["ui", "out", "new"].filter((tag) => isTagShown(filter, tag));

  it("hides toggled tags and shows tags it has not seen", () => {
    expect(shown(toggleTag(ALL_TAGS, "ui"))).toEqual(["out", "new"]);
  });

  it("shows only the soloed tag, then adds toggled ones, and keeps new tags hidden", () => {
    const solo = soloTag(ALL_TAGS, "ui");
    expect(shown(solo)).toEqual(["ui"]);
    expect(shown(toggleTag(solo, "out"))).toEqual(["ui", "out"]);
  });

  it("shows every tag when the only shown tag is soloed again", () => {
    expect(soloTag(soloTag(ALL_TAGS, "ui"), "ui")).toBe(ALL_TAGS);
    expect(shown(soloTag(toggleTag(soloTag(ALL_TAGS, "ui"), "out"), "ui"))).toEqual(["ui"]);
  });

  it("filters lines by the only-shown tags", () => {
    const lines = ["[ui] <1s>    a", "[out] <1s>    b", "c"];
    expect(filterLines(lines, { tagFilter: soloTag(ALL_TAGS, "out") })).toEqual([{ kind: "line", index: 1 }]);
  });
});

describe("script error sources", () => {
  const script = "script\\campaign\\mod\\ovn_wizard_caliph.lua";
  const message = `[string "${script}"]:1073: attempt to index a boolean value`;
  const sample = [
    "[out] <80.7s>    \tBIG FAT SCRIPT ERROR",
    `[out] <80.7s>    \t${message}`,
    "[out] <80.7s>    \tstack traceback:",
    '\t[string "script\\_lib\\mod\\pj_error_wrapping.lua"]:18: in function <...>',
  ];

  it("takes the script from the message under the header, with CRLF remnants or TAB indents", () => {
    expect(findScriptErrors(sample)).toEqual(new Map([[0, script]]));
    expect(findScriptErrors(sample.map((line) => `${line}\r`))).toEqual(new Map([[0, script]]));
    expect(findScriptErrors(["\t\tBIG FAT SCRIPT ERROR", `\t\t${message}`])).toEqual(new Map([[0, script]]));
  });

  it("ignores the game's own timestamped SCRIPT ERROR blocks", () => {
    expect(findScriptErrors(["[out] <1s>    SCRIPT ERROR, timestamp <1.0s>", message])).toEqual(new Map());
  });

  it("never takes a path from the traceback", () => {
    expect(findScriptErrors([sample[0], "no path here", sample[2], sample[3]])).toEqual(new Map());
    expect(findScriptErrors([sample[0], "no path here", sample[2], message])).toEqual(new Map());
  });

  it("has nothing for a header whose message has not arrived", () => {
    expect(findScriptErrors([sample[0]])).toEqual(new Map());
  });
});
