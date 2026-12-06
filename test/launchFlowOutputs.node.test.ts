import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  utimesSync,
  writeFileSync,
  existsSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";

import {
  applyFlowReplacements,
  captureFlowOutputStamps,
  checkCachedFlowOutputs,
  storeFlowCacheEntry,
  type FlowOutputStamp,
  finalizeFlowLaunchOutputs,
  flowPathKey,
  isCurrentFlowExecutionCache,
  resolveFlowOutputs,
  setAsideWithheldOutputs,
  type FlowOutcome,
  type SetAsideOps,
  type FlowStatus,
} from "../src/launchFlowOutputs";

const flow = (mod: string, flowFile: string, status: FlowStatus, saves: Array<[string, string[]?]>): FlowOutcome => ({
  modName: mod,
  flowFileName: flowFile,
  status,
  saves: saves.map(([outputPath, replaced = []]) => ({ outputPath, replacedPackPaths: replaced })),
});
const W = "C:\\game\\whmm_flows\\";
const M = "C:\\mods\\";
const set = (values: Iterable<string>) => [...values].map((value) => value.toLowerCase()).sort();

describe("resolveFlowOutputs", () => {
  it("withholds nothing and replaces everything when no save was refused", () => {
    const result = resolveFlowOutputs([
      flow("a.pack", "f1", "ok", [[`${W}x.pack`, [`${M}orig.pack`]], [`${W}y.pack`]]),
    ]);
    expect(result.withheldOutputPaths).toEqual([]);
    expect([...result.replacedPackPaths]).toEqual([`${M}orig.pack`]);
    expect(result.notices).toEqual([]);
  });

  it("withholds a replacement in a flow with a refusal but loads a sibling non-replacement", () => {
    const result = resolveFlowOutputs([
      flow("a.pack", "f1", "refused", [[`${W}orig.pack`, [`${M}orig.pack`]], [`${W}sibling.pack`]]),
    ]);
    expect(result.isOutputWithheld(`${W}orig.pack`)).toBe(true);
    expect(result.isOutputWithheld(`${W}sibling.pack`)).toBe(false);
    expect(result.replacedPackPaths.size).toBe(0);
    expect(result.keptOriginalPaths).toEqual([`${M}orig.pack`]);
    expect(result.notices[0]).toContain("a.pack :: f1");
    expect(result.notices[0]).toContain("The original pack is loaded instead");
  });

  it("withholds a non-replacement that shares the output with a withheld replacement", () => {
    const result = resolveFlowOutputs([
      flow("a.pack", "f1", "refused", [[`${W}orig.pack`, [`${M}orig.pack`]]]),
      flow("a.pack", "f2", "ok", [[`${W}orig.pack`]]),
    ]);
    expect(result.isOutputWithheld(`${W}orig.pack`)).toBe(true);
    expect(result.notices.join("\n")).toContain("shares its file with a withheld replacement");
  });

  it("withholds across two flows of one mod", () => {
    const result = resolveFlowOutputs([
      flow("a.pack", "f1", "ok", [[`${W}orig.pack`, [`${M}orig.pack`]]]),
      flow("a.pack", "f2", "refused", [[`${W}orig.pack`, [`${M}orig.pack`]]]),
    ]);
    expect(result.isOutputWithheld(`${W}orig.pack`)).toBe(true);
    expect(result.replacedPackPaths.size).toBe(0);
  });

  it.each([
    ["refused mod first", [true, false]],
    ["refused mod last", [false, true]],
  ])("withholds across two mods (%s)", (_label, refusedFlags) => {
    const result = resolveFlowOutputs(
      refusedFlags.map((refused, index) =>
        flow(`mod${index}.pack`, "f", refused ? "refused" : "ok", [[`${W}orig.pack`, [`${M}orig.pack`]]]),
      ),
    );
    expect(result.isOutputWithheld(`${W}orig.pack`)).toBe(true);
    expect(result.replacedPackPaths.size).toBe(0);
    expect(result.keptOriginalPaths).toEqual([`${M}orig.pack`]);
  });

  it("matches paths ignoring case and separators", () => {
    const result = resolveFlowOutputs([
      flow("a.pack", "f1", "refused", [["C:\\Game\\whmm_flows\\Orig.pack", ["C:\\Mods\\Orig.pack"]]]),
      flow("b.pack", "f2", "ok", [["c:/game/WHMM_FLOWS/orig.pack", ["c:/mods/orig.PACK"]]]),
      flow("c.pack", "f3", "ok", [["C:\\game\\whmm_flows\\\\other.pack"]]),
    ]);
    expect(result.isOutputWithheld("c:\\game\\whmm_flows\\ORIG.pack")).toBe(true);
    expect(result.isOutputWithheld("C:\\game\\whmm_flows\\other.pack")).toBe(false);
    expect(result.replacedPackPaths.size).toBe(0);
    expect(flowPathKey("C:/a//b/")).toBe(flowPathKey("c:\\A\\b"));
  });

  it("spreads transitively through a shared original and a shared output", () => {
    // R1 (refused flow) replaces O1 -> P1. Clean R2 also replaces O1 -> P2: O1 stays, so P2 may not load
    // beside it. Clean R3 replaces O3 -> P2: it shares the withheld P2, so O3 stays too. Clean R4 -> P4
    // replacing O4 is unrelated and keeps replacing.
    const result = resolveFlowOutputs([
      flow("a.pack", "f1", "refused", [[`${W}p1.pack`, [`${M}o1.pack`]]]),
      flow("b.pack", "f2", "ok", [[`${W}p2.pack`, [`${M}o1.pack`]]]),
      flow("c.pack", "f3", "ok", [[`${W}p2.pack`, [`${M}o3.pack`]]]),
      flow("d.pack", "f4", "ok", [[`${W}p4.pack`, [`${M}o4.pack`]]]),
    ]);
    expect(set(result.withheldOutputPaths)).toEqual(set([`${W}p1.pack`, `${W}p2.pack`]));
    expect(set(result.keptOriginalPaths)).toEqual(set([`${M}o1.pack`, `${M}o3.pack`]));
    expect(set(result.replacedPackPaths)).toEqual(set([`${M}o4.pack`]));
    expect(result.isOutputWithheld(`${W}p4.pack`)).toBe(false);
  });

  it("never leaves a loaded replacement for a kept original", () => {
    const outcomes = [
      flow("a.pack", "f1", "refused", [[`${W}p1.pack`, [`${M}o1.pack`, `${M}o2.pack`]]]),
      flow("b.pack", "f2", "ok", [[`${W}p2.pack`, [`${M}o2.pack`]]]),
      flow("c.pack", "f3", "ok", [[`${W}p3.pack`, [`${M}o9.pack`]], [`${W}p3b.pack`]]),
    ];
    const result = resolveFlowOutputs(outcomes);
    const kept = new Set(result.keptOriginalPaths.map(flowPathKey));
    for (const outcome of outcomes) {
      for (const save of outcome.saves) {
        const loaded = !result.isOutputWithheld(save.outputPath);
        if (loaded) expect(save.replacedPackPaths.some((original) => kept.has(flowPathKey(original)))).toBe(false);
      }
    }
    expect(result.isOutputWithheld(`${W}p2.pack`)).toBe(true);
    expect(set(result.replacedPackPaths)).toEqual(set([`${M}o9.pack`]));
  });
});

describe("finalizeFlowLaunchOutputs", () => {
  it("filters the created packs, moves withheld files aside without deleting them, and lists the notices", () => {
    const directory = mkdtempSync(path.join(tmpdir(), "whmm-withheld-"));
    try {
      const withheld = path.join(directory, "orig.pack");
      const sibling = path.join(directory, "sibling.pack");
      writeFileSync(withheld, "partial");
      writeFileSync(sibling, "ok");
      const result = finalizeFlowLaunchOutputs(
        [withheld, sibling],
        [flow("a.pack", "f1", "refused", [[withheld, ["C:\\mods\\orig.pack"]], [sibling]])],
        ["a.pack :: f1: save refused: boom"],
      );
      expect(result.createdFlowPacks).toEqual([sibling]);
      expect(result.notices[0]).toBe("a.pack :: f1: save refused: boom");
      expect(result.notices).toHaveLength(2);
      expect(existsSync(withheld)).toBe(false);
      expect(readFileSync(`${withheld}.withheld`, "utf8")).toBe("partial");
      expect(readFileSync(sibling, "utf8")).toBe("ok");
    } finally {
      rmSync(directory, { recursive: true, force: true });
    }
  });

  it("changes nothing when nothing was withheld", () => {
    const result = finalizeFlowLaunchOutputs(
      ["C:\\a.pack", "C:\\b.pack"],
      [flow("m", "f", "ok", [["C:\\a.pack"], ["C:\\b.pack"]])],
      [],
    );
    expect(result.createdFlowPacks).toEqual(["C:\\a.pack", "C:\\b.pack"]);
    expect(result.notices).toEqual([]);
  });
});

describe("resolveFlowOutputs with failed flows", () => {
  it("withholds a failed flow's replacement and never loads any of its saves", () => {
    const result = resolveFlowOutputs([
      flow("a.pack", "f1", "failed", [[`${W}orig.pack`, [`${M}orig.pack`]], [`${W}ordinary.pack`]]),
    ]);
    expect(result.isOutputWithheld(`${W}orig.pack`)).toBe(true);
    expect(result.isOutputLoadable(`${W}orig.pack`)).toBe(false);
    expect(result.isOutputWithheld(`${W}ordinary.pack`)).toBe(false);
    expect(result.isOutputLoadable(`${W}ordinary.pack`)).toBe(false);
    expect(result.replacedPackPaths.size).toBe(0);
    expect(result.keptOriginalPaths).toEqual([`${M}orig.pack`]);
  });

  it("still loads a refused flow's non-replacement save", () => {
    const result = resolveFlowOutputs([flow("a.pack", "f1", "refused", [[`${W}sibling.pack`]])]);
    expect(result.isOutputLoadable(`${W}sibling.pack`)).toBe(true);
  });

  it("loads a failed flow's ordinary output when a successful flow also wrote it", () => {
    const result = resolveFlowOutputs([
      flow("a.pack", "f1", "failed", [[`${W}shared.pack`]]),
      flow("b.pack", "f2", "ok", [[`${W}shared.pack`]]),
    ]);
    expect(result.isOutputWithheld(`${W}shared.pack`)).toBe(false);
    expect(result.isOutputLoadable(`${W}shared.pack`)).toBe(true);
    expect(result.notices).toEqual([]);
  });

  it.each([
    ["failed mod first", ["failed", "ok"]],
    ["failed mod last", ["ok", "failed"]],
  ] as const)(
    "withholds a successful replacement that shares output and original with a failed one (%s)",
    (_label, order) => {
      const result = resolveFlowOutputs(
        order.map((status, index) => flow(`mod${index}.pack`, "f", status, [[`${W}orig.pack`, [`${M}orig.pack`]]])),
      );
      expect(result.isOutputLoadable(`${W}orig.pack`)).toBe(false);
      expect(result.replacedPackPaths.size).toBe(0);
      expect(result.keptOriginalPaths).toEqual([`${M}orig.pack`]);
    },
  );

  it("spreads from a failed replacement to a successful one replacing the same original", () => {
    const result = resolveFlowOutputs([
      flow("a.pack", "f1", "failed", [[`${W}p1.pack`, [`${M}o1.pack`]]]),
      flow("b.pack", "f2", "ok", [[`${W}p2.pack`, [`${M}o1.pack`]]]),
    ]);
    expect(result.isOutputWithheld(`${W}p2.pack`)).toBe(true);
    expect(result.replacedPackPaths.size).toBe(0);
  });

  it("does not withhold anything for a failed flow without replacements", () => {
    const result = resolveFlowOutputs([
      flow("a.pack", "f1", "failed", [[`${W}x.pack`]]),
      flow("b.pack", "f2", "ok", [[`${W}y.pack`, [`${M}o.pack`]]]),
    ]);
    expect(result.withheldOutputPaths).toEqual([]);
    expect(result.notices).toEqual([]);
    expect([...result.replacedPackPaths]).toEqual([`${M}o.pack`]);
  });

  it("moves aside a failed flow's ordinary output shared with a withheld replacement, without a notice", () => {
    const result = resolveFlowOutputs([
      flow("a.pack", "f1", "refused", [[`${W}orig.pack`, [`${M}orig.pack`]]]),
      flow("b.pack", "f2", "failed", [[`${W}orig.pack`]]),
    ]);
    expect(result.withheldOutputPaths).toEqual([`${W}orig.pack`]);
    expect(result.notices).toHaveLength(1);
    expect(result.notices[0]).toContain("a.pack :: f1");
  });

  it("words each reason differently and never calls an ordinary failure a refused save", () => {
    const refused = resolveFlowOutputs([flow("a.pack", "f1", "refused", [[`${W}o.pack`, [`${M}o.pack`]]])]).notices[0];
    const failed = resolveFlowOutputs([flow("a.pack", "f1", "failed", [[`${W}o.pack`, [`${M}o.pack`]]])]).notices[0];
    const spread = resolveFlowOutputs([
      flow("a.pack", "f1", "failed", [[`${W}o.pack`, [`${M}o.pack`]]]),
      flow("b.pack", "f2", "ok", [[`${W}o.pack`, [`${M}o.pack`]]]),
    ]).notices.find((notice) => notice.startsWith("b.pack"))!;
    expect(refused).toContain("was refused for partial data");
    expect(failed).toContain("because this flow failed");
    expect(failed).not.toMatch(/refused/);
    expect(spread).toContain(
      "shares its output file with, or replaces the same original as, another withheld replacement",
    );
    expect(spread).not.toMatch(/refused|failed/);
    expect(spread).toContain("The original pack is loaded instead");
  });
});

describe("setAsideWithheldOutputs", () => {
  const withDirectory = (run: (directory: string) => void) => {
    const directory = mkdtempSync(path.join(tmpdir(), "whmm-withheld-"));
    try {
      run(directory);
    } finally {
      rmSync(directory, { recursive: true, force: true });
    }
  };

  it("never overwrites an existing .withheld file", () =>
    withDirectory((directory) => {
      const target = path.join(directory, "orig.pack");
      writeFileSync(target, "new");
      writeFileSync(`${target}.withheld`, "older");
      writeFileSync(`${target}.withheld1`, "older1");
      expect(setAsideWithheldOutputs([target])).toEqual([]);
      expect(readFileSync(`${target}.withheld`, "utf8")).toBe("older");
      expect(readFileSync(`${target}.withheld1`, "utf8")).toBe("older1");
      expect(readFileSync(`${target}.withheld2`, "utf8")).toBe("new");
      expect(existsSync(target)).toBe(false);
    }));

  it("treats a missing file as nothing to move", () =>
    withDirectory((directory) => {
      expect(setAsideWithheldOutputs([path.join(directory, "gone.pack")])).toEqual([]);
      expect(readdirSync(directory)).toEqual([]);
    }));

  it("reports a rename failure with the file and the reason, and goes on with the rest", () =>
    withDirectory((directory) => {
      const first = path.join(directory, "a.pack");
      const second = path.join(directory, "b.pack");
      writeFileSync(first, "a");
      writeFileSync(second, "b");
      const ops: SetAsideOps = {
        exists: (p) => existsSync(p),
        rename: (from, to) => {
          if (from === first) throw Object.assign(new Error("file is locked"), { code: "EBUSY" });
          writeFileSync(to, readFileSync(from));
          rmSync(from);
        },
      };
      const failures = setAsideWithheldOutputs([first, second], ops);
      expect(failures).toEqual([{ outputPath: first, reason: "file is locked" }]);
      expect(readFileSync(first, "utf8")).toBe("a");
      expect(readFileSync(`${second}.withheld`, "utf8")).toBe("b");
    }));

  it("treats an error while checking the target as a failure, not as nothing to move", () => {
    const ops: SetAsideOps = {
      exists: () => {
        throw Object.assign(new Error("access denied"), { code: "EACCES" });
      },
      rename: () => undefined,
    };
    expect(setAsideWithheldOutputs(["C:\\x\\a.pack"], ops)).toEqual([
      { outputPath: "C:\\x\\a.pack", reason: "access denied" },
    ]);
  });

  it("does not count ENOENT from the rename itself as a failure", () => {
    const ops: SetAsideOps = {
      exists: () => false,
      rename: () => {
        throw Object.assign(new Error("no such file"), { code: "ENOENT" });
      },
    };
    expect(setAsideWithheldOutputs(["C:\\x\\a.pack"], ops)).toEqual([]);
  });
});

describe("finalizeFlowLaunchOutputs when a withheld file cannot be moved", () => {
  const failingOps: SetAsideOps = {
    exists: () => false,
    rename: () => {
      throw Object.assign(new Error("sharing violation"), { code: "EBUSY" });
    },
  };
  const outcomes = [
    flow("a.pack", "f1", "failed", [[`${W}orig.pack`, [`${M}orig.pack`]]]),
    flow("b.pack", "f2", "ok", [[`${W}other.pack`]]),
  ];

  it("returns an error naming the file and the reason when another pack still loads", () => {
    const result = finalizeFlowLaunchOutputs([`${W}orig.pack`, `${W}other.pack`], outcomes, [], failingOps);
    expect(result.error).toContain(`${W}orig.pack`);
    expect(result.error).toContain("sharing violation");
    expect(result.createdFlowPacks).toEqual([`${W}other.pack`]);
    expect(result.notices.join("\n")).not.toContain("sharing violation");
  });

  it("only warns when no flow pack would load", () => {
    const result = finalizeFlowLaunchOutputs(
      [`${W}orig.pack`],
      [flow("a.pack", "f1", "failed", [[`${W}orig.pack`, [`${M}orig.pack`]]])],
      [],
      failingOps,
    );
    expect(result.error).toBeUndefined();
    expect(result.createdFlowPacks).toEqual([]);
    expect(result.notices.join("\n")).toContain("sharing violation");
    expect(result.notices.join("\n")).toContain(`${W}orig.pack`);
  });

  it("has no error when every move works", () => {
    expect(finalizeFlowLaunchOutputs([`${W}other.pack`], [outcomes[1]], []).error).toBeUndefined();
  });
});

describe("applyFlowReplacements", () => {
  it("drops replaced originals and their overwrite copies, and keeps the rest", () => {
    const mods = [{ path: "a" }, { path: "b" }, { path: "c" }];
    const entries = [{ sourcePath: "a" }, { sourcePath: "b" }];
    const result = applyFlowReplacements(mods, entries, new Set(["a"]));
    expect(result.mods).toEqual([{ path: "b" }, { path: "c" }]);
    expect(result.overwriteEntries).toEqual([{ sourcePath: "b" }]);
    expect(applyFlowReplacements(mods, entries, new Set()).mods).toEqual(mods);
  });
});

describe("flow execution cache version", () => {
  it("rejects entries of an older version and accepts the current one", () => {
    const entry = { version: 14, byGame: { wh3: {} } };
    expect(isCurrentFlowExecutionCache(entry, 15)).toBe(false);
    expect(isCurrentFlowExecutionCache({ ...entry, version: 15 }, 15)).toBe(true);
    expect(isCurrentFlowExecutionCache({ version: 15 }, 15)).toBe(false);
    expect(isCurrentFlowExecutionCache(null, 15)).toBe(false);
  });
});

describe("flow cache output check", () => {
  const withFlowsDir = (run: (dir: string) => void) => {
    const dir = mkdtempSync(path.join(tmpdir(), "whmm-flowcache-"));
    try {
      run(dir);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  };
  const stampOf = (dir: string, name: string) => {
    const stat = statSync(path.join(dir, name));
    return { fileName: name, size: stat.size, mtimeMs: stat.mtimeMs };
  };
  const rewrite = (file: string, content: string, mtime: Date) => {
    writeFileSync(file, content);
    utimesSync(file, mtime, mtime);
  };

  it("misses when a later failed launch rewrote the file with the same size and a different mtime", () =>
    withFlowsDir((dir) => {
      const file = path.join(dir, "x.pack");
      rewrite(file, "AAAA", new Date(1_700_000_000_000));
      const entryA = [stampOf(dir, "x.pack")]; // launch 1 (signature A) caches x.pack
      rewrite(file, "BBBB", new Date(1_700_000_005_000)); // launch 2 (signature B, flow failed) rewrote it
      expect(checkCachedFlowOutputs(dir, entryA).reusable).toBe(false); // launch 3 (signature A)
    }));

  it("misses when the rewritten file has another size but the mtime was restored", () =>
    withFlowsDir((dir) => {
      const file = path.join(dir, "x.pack");
      const mtime = new Date(1_700_000_000_000);
      rewrite(file, "AAAA", mtime);
      const entryA = [stampOf(dir, "x.pack")];
      rewrite(file, "BBBBBB", mtime);
      expect(checkCachedFlowOutputs(dir, entryA).reusable).toBe(false);
    }));
  const roundTrip = <T>(value: T): T => JSON.parse(JSON.stringify(value));

  it("hits for unchanged outputs after a JSON round trip and keeps their order", () =>
    withFlowsDir((dir) => {
      rewrite(path.join(dir, "b.pack"), "bb", new Date(1_700_000_000_123.456));
      rewrite(path.join(dir, "a.pack"), "aaa", new Date(1_700_000_001_000));
      const stamps = captureFlowOutputStamps(dir, [
        path.join(dir, "b.pack"),
        path.join(dir, "a.pack"),
        path.join(dir, "b.pack"),
      ]);
      expect(stamps?.map((stamp) => stamp.fileName)).toEqual(["b.pack", "a.pack"]);
      const result = checkCachedFlowOutputs(dir, roundTrip(stamps));
      expect(result).toEqual({ reusable: true, packPaths: [path.join(dir, "b.pack"), path.join(dir, "a.pack")] });
    }));

  it("hits with zero outputs", () =>
    withFlowsDir((dir) => {
      expect(checkCachedFlowOutputs(dir, [])).toEqual({ reusable: true, packPaths: [] });
    }));

  it("misses, without throwing, for a missing file or a directory in its place", () =>
    withFlowsDir((dir) => {
      rewrite(path.join(dir, "x.pack"), "x", new Date(1_700_000_000_000));
      const stamps = [stampOf(dir, "x.pack")];
      rmSync(path.join(dir, "x.pack"));
      expect(checkCachedFlowOutputs(dir, stamps)).toMatchObject({
        reusable: false,
        reason: "missing",
        fileNames: ["x.pack"],
      });
      mkdirSync(path.join(dir, "x.pack"));
      expect(checkCachedFlowOutputs(dir, stamps)).toMatchObject({ reusable: false, reason: "missing" });
    }));

  it("misses for entries without stamps, a name without a stamp, malformed values and unsafe names", () =>
    withFlowsDir((dir) => {
      rewrite(path.join(dir, "x.pack"), "x", new Date(1_700_000_000_000));
      rewrite(path.join(dir, "y.pack"), "y", new Date(1_700_000_000_000));
      const good = stampOf(dir, "x.pack");
      const bad = [
        undefined,
        null,
        ["x.pack"],
        [good, "y.pack"],
        [good, { fileName: "y.pack" }],
        [{ ...good, size: "1" }],
        [{ ...good, size: null }],
        [{ ...good, mtimeMs: Number.NaN }],
        [{ ...good, mtimeMs: Infinity }],
        [null],
        [{ ...good, fileName: "..\\x.pack" }],
        [{ ...good, fileName: "sub/x.pack" }],
        [{ ...good, fileName: ".." }],
        [{ ...good, fileName: "." }],
        [{ ...good, fileName: "" }],
        [{ ...good, fileName: 5 }],
      ];
      for (const stamps of bad)
        expect(checkCachedFlowOutputs(dir, stamps).reusable, JSON.stringify(stamps)).toBe(false);
    }));

  it("does not store an entry and removes the old one when an output cannot be stamped", () =>
    withFlowsDir((dir) => {
      rewrite(path.join(dir, "x.pack"), "x", new Date(1_700_000_000_000));
      type Entry = { signatureHash: string; createdFlowPackFiles?: FlowOutputStamp[] };
      const byGame: Partial<Record<string, Entry>> = {
        wh3: { signatureHash: "old", createdFlowPackFiles: [] },
        wh2: undefined,
      };
      expect(storeFlowCacheEntry(byGame, "wh3", { signatureHash: "new" }, dir, [path.join(dir, "gone.pack")])).toBe(
        false,
      );
      expect(byGame.wh3).toBeUndefined();
      expect(storeFlowCacheEntry(byGame, "wh3", { signatureHash: "new" }, dir, [path.join(dir, "x.pack")])).toBe(true);
      expect(byGame.wh3?.signatureHash).toBe("new");
      expect(byGame.wh3?.createdFlowPackFiles?.map((stamp) => stamp.fileName)).toEqual(["x.pack"]);
      expect(storeFlowCacheEntry(byGame, "wh3", { signatureHash: "n2" }, dir, [])).toBe(true);
      expect(byGame.wh3?.createdFlowPackFiles).toEqual([]);
    }));
});

describe("launch handler wiring (source assertions: the real startGame handler must not run in tests)", () => {
  const handler = readFileSync(path.join(process.cwd(), "src", "ipcMainListeners.ts"), "utf8");
  const lines = (pattern: RegExp) => [...handler.matchAll(pattern)].length;

  it("routes Rust launch output, notices, and errors into the existing launch logic", () => {
    const start = handler.indexOf("nativeFlows = await runLaunchFlows({");
    const fallback = handler.indexOf("const flowExecutionSignatureHash = await buildFlowExecutionSignature", start);
    const block = handler.slice(start, fallback);
    expect(start).toBeGreaterThan(0);
    expect(block).toContain("packPathSubstitutes,");
    expect(block).toContain("createdFlowPacks = nativeFlows.createdFlowPacks;");
    expect(block).toContain("replacedPackPaths.add(replacedPath)");
    expect(block).toContain("nativePatchContributionsAsHandle: nativePatchLaunch");
    expect(block).toContain("nativePatchContributionsHandle = nativeFlows.nativePatchContributionsHandle;");
    expect(block).toContain("messages: nativeFlows.notices");
    expect(block).toMatch(
      /reportGameLaunchError\(nativeFlows\.launchError\);\s*await cleanStagingAfterFailedLaunch\(\);\s*return;/,
    );
    expect(block).toContain('nativeFlows.launchError.startsWith("Native Patch flow failed: ")');
    expect(block).toContain("} else {");
    expect(fallback).toBeLessThan(handler.indexOf("applyFlowReplacements(enabledModsToLoad", start));
  });

  it("uses Rust patch prepare and launch with the addon and keeps the TS planner on the fallback branch", () => {
    const start = handler.indexOf("if (nativePatchLaunch) {");
    const fallback = handler.indexOf("const indexedPacks = new Map<string, NativePatchPack>();", start);
    const native = handler.slice(start, fallback);
    expect(start).toBeGreaterThan(0);
    expect(native).toContain("await prepareNativePatches(");
    expect(native).toContain("sourcePaths: sourcePathsByPack.get(pathIdentity(packPath))");
    expect(native).toContain("addSourcePaths(packPath, enabledModsToLoad[index].path)");
    expect(native).toContain("contributionsHandle: nativePatchContributionsHandle");
    expect(native).toContain('prepared.error?.kind === "pack"');
    expect(native).toContain("await launchNativePatches(");
    expect(native).not.toContain("readPackHeaderCached");
    expect(handler.slice(fallback)).toMatch(/readPackHeaderCached\(packPath\)[\s\S]*?buildNativePatchLaunchPlan\(/);
    expect(handler).toContain("await discardNativePatchHandle(handle)");
  });

  it("invalidates the launch cache through the addon first and keeps the TypeScript cache as the addon-off path", () => {
    const start = handler.indexOf("const invalidateCachedPackData");
    const block = handler.slice(start, handler.indexOf("const invalidateAfterPackWrite", start));
    expect(block).toContain('await invalidateLaunchCache(app.getPath("userData"), appData.currentGame)');
    expect(block.indexOf("invalidateLaunchCache(")).toBeLessThan(block.indexOf("await loadFlowExecutionCache()"));
    expect(block).toContain("delete flowCache.byGame[appData.currentGame];");
    expect(block).toContain("await saveFlowExecutionCache();");
  });

  it("keeps the TypeScript launch flow section unchanged as the addon-off branch", () => {
    const start = handler.indexOf("const flowExecutionSignatureHash = await buildFlowExecutionSignature");
    const block = handler.slice(start, handler.indexOf("applyFlowReplacements(enabledModsToLoad", start));
    for (const text of [
      "Clearing files in whmm_flows directory",
      'messages: ["Processing flows..."]',
      "resetCounterTracking()",
      "executeFlowsForPack(",
      "finalizeFlowLaunchOutputs(createdFlowPacks, allFlowOutcomes, flowRefusalNotices)",
      "`Native Patch flow failed: ${nativePatchFlowError}`",
      "storeFlowCacheEntry(",
    ]) {
      expect(block).toContain(text);
    }
  });

  it("decides cache reuse and storage with the stamp functions, not by file existence alone", () => {
    expect(handler).toContain("checkCachedFlowOutputs(whmmFlowsPath, cachedEntry.createdFlowPackFiles)");
    expect(handler).toContain("storeFlowCacheEntry(");
    expect(handler).not.toContain("createdFlowPackFileNames");
    expect(handler).not.toContain("missingCachedFlowPacks");
    const hit = handler.slice(
      handler.indexOf("checkCachedFlowOutputs(whmmFlowsPath"),
      handler.indexOf("Flow execution cache hit: reusing"),
    );
    expect(hit).not.toContain("existsSync");
  });

  it("uses version 16 in the fallback and the tested cache check", () => {
    expect(handler).toContain("const FLOW_EXECUTION_CACHE_VERSION = 16;");
    expect(handler).toContain("isCurrentFlowExecutionCache(parsed, FLOW_EXECUTION_CACHE_VERSION)");
  });

  it("decides flow outputs with the extracted functions and shows one warning toast", () => {
    expect(handler).toContain("finalizeFlowLaunchOutputs(createdFlowPacks, allFlowOutcomes, flowRefusalNotices)");
    expect(handler).toContain("createdFlowPacks = flowOutputs.createdFlowPacks;");
    expect(handler).toContain(
      "for (const replacedPath of flowOutputs.replacedPackPaths) replacedPackPaths.add(replacedPath);",
    );
    expect(handler).toContain("applyFlowReplacements(");
    expect(lines(/messages: flowOutputs\.notices/g)).toBe(1);
    // The handler no longer applies the per-pack replaced list itself.
    expect(handler).not.toContain("flowReplacedPackPaths");
    // A launch that continues must not become a launch error.
    const toastBlock = handler.slice(
      handler.indexOf("flowOutputs.notices.length > 0"),
      handler.indexOf("flowOutputs.notices.length > 0") + 500,
    );
    expect(toastBlock).not.toContain("reportGameLaunchError");
    expect(toastBlock).not.toContain("lastLaunchErrorMessage");
  });

  it("stops a launch whose withheld file could not be moved before the cache, the mod list or anything else", () => {
    const start = handler.indexOf("finalizeFlowLaunchOutputs(createdFlowPacks");
    const block = handler.slice(start, start + 900);
    expect(block).toContain("if (flowOutputs.error) {");
    expect(block).toContain("reportGameLaunchError(flowOutputs.error);");
    expect(block.match(/cleanStagingAfterFailedLaunch\(\)/g)).toHaveLength(1);
    expect(block.slice(block.indexOf("if (flowOutputs.error)"))).toMatch(
      /cleanStagingAfterFailedLaunch\(\);\s*return;\s*\}/,
    );
    const errorAt = handler.indexOf("reportGameLaunchError(flowOutputs.error)");
    expect(errorAt).toBeLessThan(handler.indexOf("const flowCache = await loadFlowExecutionCache()", start));
    expect(errorAt).toBeLessThan(handler.indexOf("applyFlowReplacements(", start));
    expect(errorAt).toBeLessThan(handler.indexOf("messages: flowOutputs.notices", start));
    expect(handler.match(/reportGameLaunchError\(flowOutputs\.error\)/g)).toHaveLength(1);
  });

  it("native patch preparation reads the same filtered pack lists", () => {
    expect(handler).toContain(".filter((entry) => !replacedPackPaths.has(entry.sourcePath))");
    expect(handler).toContain("...createdFlowPacks,");
  });

  it("reports an overwrite refusal before any overwrite side effect, then cleans up once and returns", () => {
    const start = handler.indexOf("await prepareLaunchOverwritePacks(");
    expect(start).toBeGreaterThan(0);
    const block = handler.slice(start - 400, start + 2400);
    expect(block).toContain("reportGameLaunchError(overwriteResult.message);");
    expect(block.match(/cleanStagingAfterFailedLaunch\(\)/g)).toHaveLength(1);
    expect(block).toContain("return;");
    // Neither the folder nor a pack is created by the handler itself any more.
    expect(handler).not.toMatch(/ensureDir\(overwritesDirPath\)/);
    expect(handler).not.toContain("await createOverwritePack(");
    expect(block.indexOf("reportGameLaunchError")).toBeLessThan(block.indexOf("buildExtraWorkingDirectoryLine("));
  });

  it("loads every enabled mod: nothing skips the sources of an enabled merged pack, and no .json sidecar is read", () => {
    expect(handler).not.toMatch(/mergedModsData|MergedModsData|InsideMergedMods|WithoutMergedInMods/);
    // The launch list is the sorted enabled mods, split only by data overwrites.
    expect(handler).toMatch(
      /const enabledModsWithOverwrites = sortedMods\.filter\(\s*\(iterMod\) => startGameOptions\.packDataOverwrites\[iterMod\.path\],?\s*\);\s*let enabledModsToLoad = sortedMods\.filter\(\s*\(iterMod\) => !startGameOptions\.packDataOverwrites\[iterMod\.path\],?\s*\);/,
    );
    for (const file of ["modFunctions.ts", "ipcMainListeners.ts", "packFileSerializer.ts"]) {
      const source = readFileSync(path.join(process.cwd(), "src", file), "utf8");
      expect(source).not.toMatch(/readJSON\([^)]*\.json/);
      expect(source).not.toMatch(/"reMerge"|"mergeMods"|createdMergedPack/);
    }
  });
});
