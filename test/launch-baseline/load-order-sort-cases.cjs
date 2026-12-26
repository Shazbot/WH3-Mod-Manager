// Builds the cases of `load-order-sort-golden.json` from the TypeScript (`src/loadOrderRules.ts`,
// `src/modSortingHelpers.ts`), bundled in memory with esbuild. Run `node test/launch-baseline/load-order-sort-cases.cjs`
// to rewrite the golden (needs the esbuild binary of the platform node runs on); the Rust test
// `app::load_order_rules::tests` compares `resolveLoadOrderRules` + `sortByNameAndLoadOrder` against it.
const fs = require("node:fs");
const path = require("node:path");
const esbuild = require("esbuild");

const ROOT = path.resolve(__dirname, "../..");
const load = () => {
  const { outputFiles } = esbuild.buildSync({
    stdin: {
      contents: 'export * from "./src/modSortingHelpers"; export * from "./src/loadOrderRules";',
      resolveDir: ROOT,
      loader: "ts",
    },
    bundle: true,
    platform: "node",
    format: "cjs",
    write: false,
    logLevel: "silent",
  });
  const module = { exports: {} };
  new Function("module", "exports", "require", outputFiles[0].text)(module, module.exports, require);
  return module.exports;
};

const rule = (before, after, subject, source) => ({
  before,
  after,
  subjectPackName: subject ?? after,
  ...(source ? { sourcePackName: source } : {}),
});

const handCases = () => [
  // No rules: the name sort.
  { id: "no-rules", mods: ["b.pack", "a.pack", "C.pack"], user: [] },
  // Chain, subject moves.
  { id: "simple-before", mods: ["a.pack", "b.pack", "c.pack"], user: [rule("c.pack", "a.pack", "c.pack")] },
  { id: "simple-after", mods: ["a.pack", "b.pack", "c.pack"], user: [rule("a.pack", "c.pack", "a.pack")] },
  // Names without the extension, paths, case.
  {
    id: "normalised-names",
    mods: ["Alpha.pack", "beta.pack", "gamma.pack"],
    user: [rule("GAMMA", "c:\\x\\alpha.PACK", "gamma")],
  },
  // Cycles: the rule that would loop is dropped.
  {
    id: "cycle-user",
    mods: ["a.pack", "b.pack", "c.pack"],
    user: [rule("a.pack", "b.pack"), rule("b.pack", "c.pack"), rule("c.pack", "a.pack")],
  },
  // Contradicting mod rules cancel out; user rule wins over a mod rule.
  {
    id: "contradiction",
    mods: ["a.pack", "b.pack", "c.pack"],
    user: [],
    modRules: { "a.pack": [rule("a.pack", "b.pack", "a.pack")], "b.pack": [rule("b.pack", "a.pack", "b.pack")] },
  },
  {
    id: "user-over-mod",
    mods: ["a.pack", "b.pack", "c.pack"],
    user: [rule("c.pack", "a.pack", "c.pack")],
    modRules: { "b.pack": [rule("a.pack", "c.pack", "a.pack")] },
  },
  // Missing pack: inert.
  { id: "missing-pack", mods: ["a.pack", "b.pack"], user: [rule("zzz.pack", "a.pack")], present: ["a.pack", "b.pack"] },
  // Disabled rule / pack.
  {
    id: "disabled-rule",
    mods: ["a.pack", "b.pack", "c.pack"],
    user: [],
    modRules: { "c.pack": [rule("c.pack", "a.pack", "c.pack")] },
    disabledRuleKeys: ["c.pack\tc.pack\ta.pack"],
  },
  {
    id: "disabled-pack",
    mods: ["a.pack", "b.pack", "c.pack"],
    user: [],
    modRules: { "c.pack": [rule("c.pack", "a.pack", "c.pack")] },
    disabledPackNames: ["C"],
  },
  // Pinned load orders win over rules.
  {
    id: "pinned",
    mods: [{ name: "a.pack", loadOrder: 2 }, "b.pack", "c.pack", "d.pack"],
    user: [rule("d.pack", "a.pack", "d.pack")],
  },
  {
    id: "pinned-both",
    mods: [{ name: "a.pack", loadOrder: 0 }, "b.pack", { name: "c.pack", loadOrder: 1 }, "d.pack"],
    user: [rule("c.pack", "a.pack", "c.pack")],
  },
  // Implied order between two non-subjects (a promoted mover).
  {
    id: "implied",
    mods: ["m1.pack", "m2.pack", "x1.pack", "a.pack"],
    user: [rule("m2.pack", "a.pack", "a.pack"), rule("a.pack", "x1.pack", "a.pack")],
  },
  // Mixed punctuation decides the order in which a cycle is broken.
  {
    id: "cycle-punctuation",
    mods: ["_a.pack", "-b.pack", "a b.pack", "A-c.pack", "1.pack", "!z.pack"],
    user: [],
    modRules: {
      "_a.pack": [rule("_a.pack", "-b.pack", "_a.pack")],
      "-b.pack": [rule("-b.pack", "_a.pack", "-b.pack")],
      "A-c.pack": [rule("A-c.pack", "a b.pack", "a b.pack"), rule("a b.pack", "1.pack", "1.pack")],
      "!z.pack": [rule("1.pack", "A-c.pack", "A-c.pack")],
    },
  },
  {
    id: "cycle-source-names",
    mods: ["x.pack", "y.pack", "z.pack"],
    user: [],
    modRules: {
      "Z_mod.pack": [rule("x.pack", "y.pack", "y.pack")],
      "a_mod.pack": [rule("y.pack", "z.pack", "z.pack")],
      "B-mod.pack": [rule("z.pack", "x.pack", "x.pack")],
    },
    present: ["x.pack", "y.pack", "z.pack", "Z_mod.pack", "a_mod.pack", "B-mod.pack"],
  },
];

// A small deterministic generator for the bulk.
const lcg = (seed) => () => (seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0) / 2 ** 32;
const NAMES = [
  "a",
  "B",
  "c_d",
  "e-f",
  "G h",
  "i1",
  "J2",
  "k.k",
  "!l",
  "_m",
  "N",
  "o3",
  "P-p",
  "q_Q",
  "r",
  "S",
  "t9",
  "u u",
  "V",
  "w",
];
const bulkCases = (count) => {
  const random = lcg(20261221);
  const pick = (list) => list[Math.floor(random() * list.length)];
  const cases = [];
  for (let n = 0; n < count; n++) {
    const size = 2 + Math.floor(random() * 9);
    const pool = [...NAMES]
      .sort(() => random() - 0.5)
      .slice(0, size)
      .map((name) => `${name}.pack`);
    const mods = pool.map((name) => (random() < 0.2 ? { name, loadOrder: Math.floor(random() * size) } : name));
    const present = random() < 0.2 ? pool.slice(0, -1) : pool;
    const pickName = () => (random() < 0.1 ? "ghost.pack" : pick(pool));
    const mkRule = (source) => {
      const before = pickName();
      const after = pickName();
      return rule(before, after, random() < 0.1 ? "other.pack" : random() < 0.5 ? before : after, source);
    };
    const user = Array.from({ length: Math.floor(random() * 4) }, () => mkRule());
    const modRules = {};
    for (let m = Math.floor(random() * 4); m > 0; m--) {
      const source = pick(pool);
      (modRules[source] ??= []).push(mkRule(source));
    }
    const disabledPackNames = random() < 0.15 ? [pick(pool)] : [];
    cases.push({ id: `bulk-${n}`, mods, user, modRules, present, disabledPackNames });
  }
  return cases;
};

const buildCases = () => {
  const ts = load();
  const cases = [];
  for (const input of [...handCases(), ...bulkCases(250)]) {
    const userRules = input.user.map((r) => ({ ...r }));
    const modRules = input.modRules ?? {};
    const mods = input.mods.map((mod) => (typeof mod === "string" ? { name: mod } : { ...mod }));
    const presentPackNames = input.present ?? mods.map((mod) => mod.name);
    const disabledRuleKeys = input.disabledRuleKeys ?? [];
    const disabledPackNames = input.disabledPackNames ?? [];
    const { edges } = ts.resolveLoadOrderRules({
      userRules: userRules.map((r) => ({ ...r })),
      modRules: Object.fromEntries(Object.entries(modRules).map(([k, v]) => [k, v.map((r) => ({ ...r }))])),
      disabledRuleKeys,
      disabledPackNames,
      presentPackNames,
    });
    const expected = ts
      .sortByNameAndLoadOrder(
        mods.map((mod) => ({ ...mod })),
        edges,
      )
      .map((mod) => mod.name);
    cases.push({
      id: input.id,
      input: { mods, userRules, modRules, disabledRuleKeys, disabledPackNames, presentPackNames },
      edgeCount: edges.edgeCount,
      expected,
    });
  }
  return { generatedWith: "src/loadOrderRules.ts + src/modSortingHelpers.ts via esbuild", cases };
};

if (require.main === module) {
  const target = path.join(__dirname, "load-order-sort-golden.json");
  fs.writeFileSync(target, `${JSON.stringify(buildCases(), null, 1)}\n`);
  console.log(`wrote ${target}`);
}
module.exports = { buildCases };
