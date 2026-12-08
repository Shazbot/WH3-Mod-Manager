// Unit test of the S17 dump comparer (test/helpers/visualsSessionCompare.ts) on two tiny hand-made dumps: a TypeScript
// oracle and a "Rust" dump that follows D-PRIORITY (the first sorted mod wins). Pure; no addon, no packs.
import { describe, expect, it } from "vitest";

import {
  candidatesOf,
  compareDumps,
  isContested,
  parseJsonLines,
  recomputeWinners,
  resolveIn,
  rustOrder,
  tsOrder,
  type DumpRecord,
  type ModelPack,
  type ResolveRecord,
} from "../helpers/visualsSessionCompare";

const VMD = "variantmeshes\\variantmeshdefinitions\\";
// low to high priority, as a session lists them: vanilla (variants, data), then the mods in sorted order
const session: ModelPack[] = [
  {
    packPath: "D:\\data\\variants.pack",
    isMod: false,
    names: [`${VMD}shared.variantmeshdefinition`, `${VMD}vanilla_only.variantmeshdefinition`],
  },
  { packPath: "D:\\data\\data.pack", isMod: false, names: [`${VMD}shared.variantmeshdefinition`] },
  {
    packPath: "D:\\mods\\!!a.pack",
    isMod: true,
    names: [`${VMD}Shared.variantmeshdefinition`, `${VMD}only_a.variantmeshdefinition`],
  },
  { packPath: "D:\\mods\\!a.pack", isMod: true, names: [`${VMD}shared.variantmeshdefinition`] },
  {
    packPath: "D:\\mods\\b.pack",
    isMod: true,
    names: [`${VMD}shared.variantmeshdefinition`, `${VMD}only_b.variantmeshdefinition`],
  },
];

const resolveRecord = (
  id: string,
  input: string,
  packPathWinner: string | undefined,
  preferred?: string,
): ResolveRecord => {
  const options = { variantMeshDefinitionFallback: true, preferredPackPath: preferred };
  const candidates = candidatesOf(session, input, options);
  const winner = resolveIn(tsOrder(session, preferred), input, options);
  expect(winner?.packPath, `${id}: hand-made oracle disagrees with the rule`).toBe(packPathWinner);
  return {
    id,
    kind: "resolve",
    input,
    options: { preferredPackPath: preferred },
    requested: `${VMD}${input}.variantmeshdefinition`,
    result: winner,
    candidates,
    modPackPaths: session.filter((pack) => pack.isMod).map((pack) => pack.packPath),
    sessionPackPaths: session.map((pack) => pack.packPath),
    sha256: id,
  } as unknown as ResolveRecord;
};

describe("Visuals session dump comparer", () => {
  it("orders packs by today's rule and by D-PRIORITY", () => {
    expect(tsOrder(session).map((pack) => pack.packPath.split("\\").pop())).toEqual([
      "b.pack",
      "!a.pack",
      "!!a.pack",
      "data.pack",
      "variants.pack",
    ]);
    expect(rustOrder(session).map((pack) => pack.packPath.split("\\").pop())).toEqual([
      "!!a.pack",
      "!a.pack",
      "b.pack",
      "data.pack",
      "variants.pack",
    ]);
    // the preferred pack goes first under both rules, and an unknown one is ignored
    expect(tsOrder(session, "D:\\data\\variants.pack")[0].packPath).toBe("D:\\data\\variants.pack");
    expect(rustOrder(session, "D:\\mods\\b.pack")[0].packPath).toBe("D:\\mods\\b.pack");
    expect(rustOrder(session, "D:\\nope.pack").map((pack) => pack.packPath)).toEqual(
      rustOrder(session).map((pack) => pack.packPath),
    );
  });

  it("finds the winner of both rules with the extension completion and case folding", () => {
    expect(resolveIn(tsOrder(session), "shared", { variantMeshDefinitionFallback: true })?.packPath).toBe(
      "D:\\mods\\b.pack",
    );
    const rust = resolveIn(rustOrder(session), "shared", { variantMeshDefinitionFallback: true });
    expect(rust).toEqual({ packPath: "D:\\mods\\!!a.pack", fileName: `${VMD}Shared.variantmeshdefinition` });
    expect(isContested(session, "shared", { variantMeshDefinitionFallback: true })).toBe(true);
    expect(isContested(session, "only_a", { variantMeshDefinitionFallback: true })).toBe(false);
    expect(isContested(session, "vanilla_only", { variantMeshDefinitionFallback: true })).toBe(false);
    expect(
      isContested(session, "shared", { variantMeshDefinitionFallback: true, preferredPackPath: "D:\\data\\data.pack" }),
    ).toBe(false);
  });

  it("classifies a Rust dump against the oracle: equal, expected D-PRIORITY, unexpected, missing", () => {
    const tsShared = resolveRecord("resolve/shared", "shared", "D:\\mods\\b.pack");
    const tsOnlyA = resolveRecord("resolve/only_a", "only_a", "D:\\mods\\!!a.pack");
    const tsPreferred = resolveRecord(
      "resolve/shared_preferred",
      "shared",
      "D:\\data\\data.pack",
      "D:\\data\\data.pack",
    );
    const tsTree: DumpRecord = {
      id: "extract/tree",
      kind: "tree",
      sha256: "aaa",
      contested: [`${VMD}shared.variantmeshdefinition`],
    };
    const tsPlain: DumpRecord = { id: "catalog/plain", kind: "catalog", sha256: "bbb" };
    const tsLost: DumpRecord = { id: "catalog/lost", kind: "catalog", sha256: "ccc" };
    const oracle: DumpRecord[] = [tsShared, tsOnlyA, tsPreferred, tsTree, tsPlain, tsLost];

    const rust: DumpRecord[] = [
      // the first sorted mod wins now: expected
      {
        ...tsShared,
        result: { packPath: "D:\\mods\\!!a.pack", fileName: `${VMD}Shared.variantmeshdefinition` },
      } as unknown as DumpRecord,
      tsOnlyA,
      tsPreferred,
      { ...tsTree, sha256: "different" },
      { ...tsPlain, sha256: "different" },
      { id: "extra", kind: "catalog", sha256: "x" },
    ];
    const comparison = compareDumps(oracle, rust);
    const verdicts = Object.fromEntries(comparison.comparisons.map((entry) => [entry.id, entry.verdict]));
    expect(verdicts).toEqual({
      "resolve/shared": "expected-D-PRIORITY",
      "resolve/only_a": "equal",
      "resolve/shared_preferred": "equal",
      "extract/tree": "expected-D-PRIORITY",
      "catalog/plain": "unexpected",
      "catalog/lost": "missing-in-rust",
      extra: "extra-in-rust",
    });
    expect(comparison.counts).toEqual({
      equal: 2,
      "expected-D-PRIORITY": 2,
      unexpected: 1,
      "missing-in-rust": 1,
      "extra-in-rust": 1,
    });
    expect(comparison.failures.map((entry) => entry.id).sort()).toEqual(["catalog/lost", "catalog/plain", "extra"]);
  });

  it("flags a Rust resolve that follows neither rule, and an oracle that breaks today's rule", () => {
    const tsShared = resolveRecord("resolve/shared", "shared", "D:\\mods\\b.pack");
    // Rust answering with the old winner is NOT expected any more
    const stillOld = compareDumps([tsShared as unknown as DumpRecord], [tsShared as unknown as DumpRecord]);
    expect(stillOld.comparisons[0].verdict).toBe("unexpected");
    expect(stillOld.comparisons[0].detail).toContain("the rule gives D:\\mods\\!!a.pack");
    const broken = {
      ...tsShared,
      result: { packPath: "D:\\mods\\!a.pack", fileName: `${VMD}shared.variantmeshdefinition` },
    };
    const verdict = compareDumps([broken as unknown as DumpRecord], [tsShared as unknown as DumpRecord]);
    expect(verdict.comparisons[0].detail).toContain("oracle");
    // recomputation from the record alone gives the same winners as the pack model
    expect(recomputeWinners(tsShared).rust?.packPath).toBe("D:\\mods\\!!a.pack");
    expect(recomputeWinners(tsShared).ts?.packPath).toBe("D:\\mods\\b.pack");
  });

  it("parses JSON lines and ignores blank lines", () => {
    const records = parseJsonLines('{"id":"a","kind":"x","sha256":"1"}\n\n{"id":"b","kind":"x","sha256":"2"}\n');
    expect(records.map((record) => record.id)).toEqual(["a", "b"]);
  });
});
