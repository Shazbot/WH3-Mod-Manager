import { createHash } from "node:crypto";

import type { OptimizerKeyBase, KeyedConsumer } from "../../../src/workshopModOptimizer/cacheKey";
import { DEFAULT_WORKSHOP_OPTIMIZER_OPTIONS, type WorkshopOptimizerOptions } from "../../../src/workshopModOptimizer/options";
import type { OptimizerModules } from "./modules";

const sha32 = (text: string) => createHash("sha256").update(text).digest("hex").slice(0, 32);
const comparable = (path: string) => path.replace(/\//g, "\\").toLowerCase();

/**
 * The hashed JSON text of a key, built from the audit's description (plain byte order for the option
 * names, `Math.round` for mtimes). The generator checks it against the production key, so the text in
 * the fixture is proven to be what is hashed.
 */
export const keyJsonText = (
  kind: "exact" | "narrow",
  base: OptimizerKeyBase,
  consumers: readonly KeyedConsumer[],
): string => {
  const options = Object.fromEntries(Object.entries(base.options).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)));
  const parts = {
    profile: base.profile,
    options,
    source: { name: base.source.name.toLowerCase(), size: base.source.size, mtimeMs: Math.round(base.source.mtimeMs) },
    output: base.outputVersion,
    game: base.gameIdentity,
    schema: base.schemaDigest,
  };
  const rows = consumers.map((consumer) => [
    comparable(consumer.path),
    consumer.size,
    Math.round(consumer.mtimeMs),
    consumer.beforeSource,
  ]);
  return JSON.stringify(
    kind === "exact" ? { kind, ...parts, scan: base.scanVersion, consumers: rows } : { kind, ...parts, consumers: rows },
  );
};

interface KeyCaseInput {
  name: string;
  base: OptimizerKeyBase;
  consumers: KeyedConsumer[];
  /** Indices of `consumers` the narrow key covers. */
  narrowSubset: number[];
}

const GAME = "g".repeat(32);

const makeBase = (override: Partial<OptimizerKeyBase> = {}, modules?: OptimizerModules): OptimizerKeyBase => ({
  profile: "wh3-visual-v1",
  options: modules ? modules.hostRunner.buildCacheOptions(true) : {},
  source: { name: "Mod.pack", size: 1000, mtimeMs: 1700000000000.25 },
  outputVersion: 3,
  scanVersion: 2,
  gameIdentity: GAME,
  schemaDigest: "none",
  ...override,
});

const consumer = (path: string, size: number, mtimeMs: number, beforeSource: boolean): KeyedConsumer => ({
  path,
  size,
  mtimeMs,
  beforeSource,
});

const flipped = (): Partial<WorkshopOptimizerOptions> => {
  const result: Record<string, boolean | string> = {};
  for (const [key, value] of Object.entries(DEFAULT_WORKSHOP_OPTIMIZER_OPTIONS)) {
    result[key] = typeof value === "boolean" ? !value : key === "armyScope" ? "culture" : "pack";
  }
  return result as Partial<WorkshopOptimizerOptions>;
};

export const buildKeyCaseInputs = (modules: OptimizerModules): KeyCaseInput[] => {
  const hr = modules.hostRunner;
  const options = hr.buildCacheOptions(true);
  const A = consumer("C:/W/A.pack", 1, 1.5, true);
  const B = consumer("C:\\w\\b.pack", 2, 2.5, false);
  const cases: KeyCaseInput[] = [
    {
      // The audit section 3 example, as measured.
      name: "audit example",
      base: makeBase({
        source: { name: "Ünï.pack\u2028", size: 123, mtimeMs: 1700000000123.5 },
        options,
      }),
      consumers: [A, B],
      narrowSubset: [0],
    },
    { name: "empty consumers", base: makeBase({ options }), consumers: [], narrowSubset: [] },
    {
      name: "all consumers relevant, after and before",
      base: makeBase({ options }),
      consumers: [consumer("C:\\w\\one.pack", 10, 1000, true), consumer("C:\\w\\two.pack", 20, 2000, false)],
      narrowSubset: [0, 1],
    },
    {
      name: "consumer order is part of the key",
      base: makeBase({ options }),
      consumers: [consumer("C:\\w\\two.pack", 20, 2000, false), consumer("C:\\w\\one.pack", 10, 1000, true)],
      narrowSubset: [0, 1],
    },
    {
      name: "slash and backslash paths hash alike",
      base: makeBase({ options }),
      consumers: [consumer("C:/Workshop/Sub/a.pack", 5, 50, true), consumer("C:\\Workshop\\Sub\\a.pack", 5, 50, true)],
      narrowSubset: [0, 1],
    },
    {
      name: "upper-case names",
      base: makeBase({ options, source: { name: "UPPER CASE Name.PACK", size: 1, mtimeMs: 10 } }),
      consumers: [consumer("D:\\MODS\\UPPER.PACK", 1, 10, false)],
      narrowSubset: [0],
    },
    {
      name: "non-ascii names, sigma and U+2028",
      base: makeBase({ options, source: { name: "ΟΔΥΣΣΕΥΣ \u2028 ünï \u00dF İ.pack", size: 7, mtimeMs: 77 } }),
      consumers: [consumer("C:\\w\\ΑΣ ünï\u2029.pack", 3, 33, true), consumer("C:\\w\\日本語.pack", 4, 44, false)],
      narrowSubset: [0, 1],
    },
    {
      name: "control character U+0001 and DEL in names",
      base: makeBase({ options, source: { name: "a\u0001b\u007fc.pack", size: 1, mtimeMs: 1 } }),
      consumers: [consumer("C:\\w\\x\u0001y.pack", 1, 1, true), consumer("C:\\w\\q\u007fr.pack", 1, 1, true)],
      narrowSubset: [0, 1],
    },
    {
      name: "quote, backslash and other escapes in names",
      base: makeBase({ options, source: { name: 'q"uote\\back\tt\nn\rr\bb\ff.pack', size: 1, mtimeMs: 1 } }),
      consumers: [consumer('C:\\w\\"q".pack', 1, 1, true)],
      narrowSubset: [0],
    },
    {
      name: "mtime x.5 rounds up",
      base: makeBase({ options, source: { name: "m.pack", size: 1, mtimeMs: 1700000000000.5 } }),
      consumers: [consumer("C:\\w\\a.pack", 1, 2.5, true), consumer("C:\\w\\b.pack", 1, 3.5, true)],
      narrowSubset: [0, 1],
    },
    {
      name: "mtime just below .5",
      base: makeBase({ options, source: { name: "m.pack", size: 1, mtimeMs: 1700000000000.4998 } }),
      consumers: [consumer("C:\\w\\a.pack", 1, 4.4999999, true), consumer("C:\\w\\b.pack", 1, 1700000000000.4998, false)],
      narrowSubset: [0, 1],
    },
    {
      name: "mtime just above .5",
      base: makeBase({ options, source: { name: "m.pack", size: 1, mtimeMs: 1700000000000.5002 } }),
      consumers: [consumer("C:\\w\\a.pack", 1, 4.5000001, true), consumer("C:\\w\\b.pack", 1, 1700000000000.5002, false)],
      narrowSubset: [0, 1],
    },
    {
      name: "mtime near zero and the round-half edge",
      base: makeBase({ options, source: { name: "m.pack", size: 1, mtimeMs: 0.49999999999999994 } }),
      consumers: [consumer("C:\\w\\a.pack", 1, 0, true), consumer("C:\\w\\b.pack", 1, 0.5, true)],
      narrowSubset: [0, 1],
    },
    {
      name: "large sizes above 2^32 and near 2^53",
      base: makeBase({ options, source: { name: "big.pack", size: 2 ** 32 + 5, mtimeMs: 1700000000000 } }),
      consumers: [
        consumer("C:\\w\\huge.pack", 2 ** 53 - 1, 1700000000001, true),
        consumer("C:\\w\\mid.pack", 2 ** 32, 8640000000000000, false),
        consumer("C:\\w\\edge.pack", 4294967295, 9007199254740991, false),
      ],
      narrowSubset: [0, 1, 2],
    },
    { name: "outputVersion 0 and scanVersion 0", base: makeBase({ options, outputVersion: 0, scanVersion: 0 }), consumers: [B], narrowSubset: [0] },
    {
      name: "every option off its default",
      base: makeBase({ options: hr.buildCacheOptions(false, flipped() as WorkshopOptimizerOptions) }),
      consumers: [A, B],
      narrowSubset: [1],
    },
    {
      name: "rigid compression off, defaults",
      base: makeBase({ options: hr.buildCacheOptions(false) }),
      consumers: [A],
      narrowSubset: [0],
    },
    {
      name: "one non-default string option",
      base: makeBase({ options: hr.buildCacheOptions(true, { ...DEFAULT_WORKSHOP_OPTIMIZER_OPTIONS, armyScope: "culture" }) }),
      consumers: [A],
      narrowSubset: [0],
    },
    {
      name: "all 20 option names inserted in reverse order sort back",
      base: makeBase({
        options: Object.fromEntries(Object.entries(hr.buildCacheOptions(true, flipped() as WorkshopOptimizerOptions)).reverse()),
      }),
      consumers: [A],
      narrowSubset: [0],
    },
    {
      name: "schema digest and game identity are plain strings",
      base: makeBase({ options, gameIdentity: "c01437b61f5e3e371982a7c770989b8e", schemaDigest: "a".repeat(64) }),
      consumers: [A, B],
      narrowSubset: [0, 1],
    },
  ];
  return cases;
};

export const generateKeyCases = (modules: OptimizerModules) => {
  const cases = buildKeyCaseInputs(modules).map((input) => {
    const exactJson = keyJsonText("exact", input.base, input.consumers);
    const narrowConsumers = input.narrowSubset.map((index) => input.consumers[index]);
    const narrowJson = keyJsonText("narrow", input.base, narrowConsumers);
    const exactKey = modules.cacheKey.buildExactKey(input.base, input.consumers);
    const narrowKey = modules.cacheKey.buildNarrowKey(input.base, narrowConsumers);
    // The text in the fixture must be what the module hashes.
    if (sha32(exactJson) !== exactKey) throw new Error(`exact key text does not hash to the key: ${input.name}`);
    if (sha32(narrowJson) !== narrowKey) throw new Error(`narrow key text does not hash to the key: ${input.name}`);
    return { ...input, exactJson, exactKey, narrowJson, narrowKey };
  });
  return {
    description:
      "Cache keys: sha256(JSON text).hex[0..32]. mtimeMs inputs are the unrounded doubles, Math.round is applied before hashing. exactJson/narrowJson are the hashed texts.",
    cases,
  };
};
