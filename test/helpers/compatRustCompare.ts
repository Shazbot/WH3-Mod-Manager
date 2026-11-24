// Normalisation and comparison of the TypeScript getCompatData result with the Rust `compat_check` result.
//   - Lua errors: luaparse and full_moon word their messages differently, so a Lua error is compared by its file and
//     the line number inside its `[line:col]` prefix only.
//   - The TypeScript result goes through JSON by the caller, so `undefined` fields vanish like they do on the wire.
//   - `xmlFallbackFiles` and `loadWarnings` have no TypeScript counterpart; they are not compared.
export const SECTIONS = [
  "packFileCollisions",
  "packTableCollisions",
  "uniqueIdsCollisions",
  "scriptListenerCollisions",
  "packFileAnalysisErrors",
  "missingFileRefs",
  "missingTableReferences",
] as const;
export type Section = (typeof SECTIONS)[number];

export const countItems = (value: unknown): number => {
  if (Array.isArray(value)) return value.length;
  if (value && typeof value === "object") {
    return Object.values(value).reduce((sum: number, v) => sum + countItems(v), 0);
  }
  return 0;
};

const luaLine = (msg: string) => /^\[(\d+):\d+\]/.exec(msg)?.[1] ?? "?";

const normaliseErrors = (value: Record<string, Record<string, Record<string, unknown>[]>>) => {
  const out: typeof value = {};
  for (const [pack, files] of Object.entries(value)) {
    out[pack] = {};
    for (const [file, errors] of Object.entries(files)) {
      out[pack][file] = errors.map((error) =>
        file.endsWith(".lua") ? { ...error, msg: `lua error at line ${luaLine(String(error.msg))}` } : error,
      );
    }
  }
  return out;
};

/** Records compare without key order (JS object order differs only by integer-like keys); arrays keep their order. */
export const sortKeys = (value: unknown): unknown => {
  if (Array.isArray(value)) return value.map(sortKeys);
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>)
        .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
        .map(([k, v]) => [k, sortKeys(v)]),
    );
  }
  return value;
};

interface CompatSections {
  packFileCollisions: unknown;
  packTableCollisions: unknown;
  uniqueIdsCollisions: unknown;
  scriptListenerCollisions: unknown;
  packFileAnalysisErrors: unknown;
  missingFileRefs: unknown;
  missingTableReferences: unknown;
}

export const normaliseCompat = (result: Record<string, unknown>): Record<Section, unknown> => {
  const r = result as unknown as CompatSections;
  return {
    packFileCollisions: r.packFileCollisions,
    packTableCollisions: r.packTableCollisions,
    uniqueIdsCollisions: r.uniqueIdsCollisions,
    scriptListenerCollisions: r.scriptListenerCollisions,
    packFileAnalysisErrors: normaliseErrors(r.packFileAnalysisErrors as never),
    missingFileRefs: r.missingFileRefs,
    missingTableReferences: r.missingTableReferences,
  };
};

const stable = (value: unknown): string => JSON.stringify(value);

/** Human readable difference between two sections: items only on one side, or the same items in another order. */
export const describeDifference = (name: string, ts: unknown, rust: unknown): string[] => {
  const lines: string[] = [];
  const items = (v: unknown): string[] => {
    if (Array.isArray(v)) return v.map(stable);
    const out: string[] = [];
    for (const [k, inner] of Object.entries((v ?? {}) as Record<string, unknown>)) {
      if (Array.isArray(inner)) {
        if (inner.length === 0) out.push(stable([k, "(empty)"]));
        for (const item of inner) out.push(stable([k, item]));
      } else {
        for (const [k2, list] of Object.entries(inner as Record<string, unknown[]>)) {
          if (list.length === 0) out.push(stable([k, k2, "(empty)"]));
          for (const item of list) out.push(stable([k, k2, item]));
        }
      }
    }
    return out;
  };
  const a = items(ts);
  const b = items(rust);
  const setA = new Set(a);
  const setB = new Set(b);
  const onlyTs = a.filter((x) => !setB.has(x));
  const onlyRust = b.filter((x) => !setA.has(x));
  lines.push(
    `${name}: ts items ${a.length}, rust items ${b.length}, only-ts ${onlyTs.length}, only-rust ${onlyRust.length}`,
  );
  for (const x of onlyTs.slice(0, 5)) lines.push(`  only TS:   ${x.slice(0, 600)}`);
  for (const x of onlyRust.slice(0, 5)) lines.push(`  only Rust: ${x.slice(0, 600)}`);
  if (onlyTs.length === 0 && onlyRust.length === 0 && a.length === b.length) {
    const index = a.findIndex((x, i) => x !== b[i]);
    lines.push(
      index >= 0
        ? `  same items, different order at ${index}: ${a[index].slice(0, 300)} <> ${b[index].slice(0, 300)}`
        : "  same items",
    );
  }
  return lines;
};

/** One line per section, plus the differences; `differences` is empty when every section is identical. */
export const compareCompat = (tsResult: Record<string, unknown>, rustResult: Record<string, unknown>) => {
  const ts = normaliseCompat(tsResult);
  const rust = normaliseCompat(rustResult);
  const summary: string[] = [];
  const differences: string[] = [];
  const different: Section[] = [];
  for (const section of SECTIONS) {
    const same = stable(sortKeys(ts[section])) === stable(sortKeys(rust[section]));
    summary.push(
      `${section}: ts ${countItems(ts[section])}, rust ${countItems(rust[section])} -> ${same ? "IDENTICAL" : "DIFFERENT"}`,
    );
    if (!same) {
      different.push(section);
      differences.push(...describeDifference(section, ts[section], rust[section]));
    }
  }
  return { summary, differences, different };
};
