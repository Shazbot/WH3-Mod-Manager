import type { XmlCheckResult } from "../../src/modCompat/fileSyntaxChecks";

const normalizeXmlResult = (r: XmlCheckResult) => ({
  values: r.values ?? null,
  error: r.error ? { msg: r.error.msg, line: r.error.line, col: r.error.col ?? null } : null,
  fallback: !!r.fallback,
});

/**
 * Inputs on which fast-xml-parser's own bugs show (S1b-3a, decided by the user): an attribute named `hasOwnProperty`
 * (validator TypeError), a tag named `hasOwnProperty` followed by a colliding sibling (`compress` TypeError) and a
 * repeated `__proto__` attribute (never reported). The native check treats all of them as ordinary names, so they
 * are pinned by their own test instead of being compared with the JavaScript result.
 */
export const isIntentionalXmlDifference = (text: string): boolean =>
  text.includes("hasOwnProperty") || /__proto__\s*=/.test(text);

/** Short description of the first difference, or undefined when equal (or an intentional difference). */
export function diffXmlCheckResults(js: XmlCheckResult, native: XmlCheckResult, text?: string): string | undefined {
  if (text !== undefined && isIntentionalXmlDifference(text)) return undefined;
  const a = normalizeXmlResult(js);
  const b = normalizeXmlResult(native);
  if (a.fallback !== b.fallback) return `fallback js=${a.fallback} native=${b.fallback}`;
  if (JSON.stringify(a.error) !== JSON.stringify(b.error)) return `error js=${JSON.stringify(a.error)} native=${JSON.stringify(b.error)}`;
  const av = a.values;
  const bv = b.values;
  if (!av || !bv) return av === bv ? undefined : `values js=${av ? av.length : "none"} native=${bv ? bv.length : "none"}`;
  if (av.length !== bv.length) return `values length js=${av.length} native=${bv.length}`;
  for (let i = 0; i < av.length; i++) {
    if (av[i] !== bv[i]) return `values[${i}] js=${JSON.stringify(av[i])} native=${JSON.stringify(bv[i])}`;
  }
  return undefined;
}
