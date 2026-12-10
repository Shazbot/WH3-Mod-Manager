import * as fs from "node:fs";
import * as path from "node:path";

/** `test/fixtures/workshopOptimizer/`: shared with the Rust tests through `include_str!`. */
export const FIXTURE_DIRECTORY = path.join(__dirname, "..", "..", "fixtures", "workshopOptimizer");

export const updateGoldens = () => process.env.WHMM_UPDATE_GOLDENS === "1";

export const fixturePath = (name: string) => path.join(FIXTURE_DIRECTORY, name);

export const readFixture = (name: string): unknown => JSON.parse(fs.readFileSync(fixturePath(name), "utf8"));

export const writeFixture = (name: string, value: unknown) => {
  fs.mkdirSync(FIXTURE_DIRECTORY, { recursive: true });
  fs.writeFileSync(fixturePath(name), `${JSON.stringify(value, null, 1)}\n`);
};

/** Replaces every `\` and `/` by `/` after a placeholder such as `$ROOT`, so fixtures do not depend on the OS. */
export const normalizeSeparators = (value: string) =>
  value.replace(/(\$[A-Z]+)([\\/][^\s"]*)?/g, (_match, placeholder: string, rest?: string) =>
    rest ? placeholder + rest.replace(/\\/g, "/") : placeholder,
  );

/** Maps every string inside `value`; object key order is kept. */
export const mapStrings = (value: unknown, map: (text: string) => string): unknown => {
  if (typeof value === "string") return map(value);
  if (Array.isArray(value)) return value.map((item) => mapStrings(item, map));
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, mapStrings(item, map)]));
  }
  return value;
};

/** Replaces the real directories by placeholders (`[real, "$ROOT"]`), longest first. */
export const makePathNormalizer = (replacements: [string, string][]) => {
  const ordered = [...replacements].sort((first, second) => second[0].length - first[0].length);
  return (text: string) => {
    let result = text;
    for (const [real, placeholder] of ordered) result = result.split(real).join(placeholder);
    result = result.replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<uuid>");
    return normalizeSeparators(result);
  };
};
