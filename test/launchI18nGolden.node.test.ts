import { createRequire } from "node:module";
import * as fs from "node:fs";
import * as nodePath from "node:path";
import { describe, expect, it } from "vitest";

const require = createRequire(import.meta.url);
const { buildCases } = require("./launch-baseline/launch-i18n-cases.cjs") as {
  buildCases: () => Promise<{ generatedWith: string; cases: unknown[] }>;
};

// The Rust launch translator (`native/crates/whmm-backend/src/app/launch_i18n.rs`) is checked against the same file.
describe("launch i18n golden", () => {
  it("matches what i18next produces for the 16 main-process launch keys in all 11 languages", async () => {
    const golden = JSON.parse(
      fs.readFileSync(nodePath.resolve(__dirname, "launch-baseline/launch-i18n-golden.json"), "utf8"),
    ) as { generatedWith: string; cases: unknown[] };
    const current = await buildCases();
    expect(current.cases).toEqual(golden.cases);
    expect(new Set((current.cases as { lng: string }[]).map((entry) => entry.lng)).size).toBe(11);
  });
});
