import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

import { getNativeBinding, getNativeMode } from "../src/native/loader";
import { runFrozenNativePatchFixture } from "./helpers/nativePatchParity/rustHarness";
import { relaxDecode, relaxHelper, relaxPlanner } from "./helpers/nativePatchParity/normalize";
import type { ParityInput } from "./helpers/nativePatchParity/types";

const FIXTURE_ROOT = path.join(__dirname, "fixtures", "nativePatchParity");
const sha256 = (value: Uint8Array | string) => createHash("sha256").update(value).digest("hex");
const names = fs.readdirSync(FIXTURE_ROOT, { withFileTypes: true }).filter((item) => item.isDirectory()).map((item) => item.name).sort();
const fixtures = names.map((name) => ({
  name,
  input: JSON.parse(fs.readFileSync(path.join(FIXTURE_ROOT, name, "input.json"), "utf8")) as ParityInput,
  golden: JSON.parse(fs.readFileSync(path.join(FIXTURE_ROOT, name, "golden.json"), "utf8")) as {
    observation: unknown;
    rustExpected?: { difference?: string; expect?: unknown };
  },
}));
const nativeAvailable = () => getNativeMode() !== "off" && getNativeBinding() !== undefined;

describe("Rust native patch frozen fixtures", () => {
  it("keeps the 428 frozen input/golden pairs pinned by manifest.json", () => {
    const manifest = JSON.parse(fs.readFileSync(path.join(FIXTURE_ROOT, "manifest.json"), "utf8")) as {
      files: Record<string, string>;
    };
    const actual: Record<string, string> = {};
    for (const name of names) {
      for (const file of ["input.json", "golden.json"]) {
        const relative = `${name}/${file}`;
        actual[relative] = sha256(fs.readFileSync(path.join(FIXTURE_ROOT, relative)));
      }
    }
    expect(actual).toEqual(manifest.files);
    expect(names).toHaveLength(428);
  });

  describe.skipIf(!nativeAvailable())("Rust diagnostic operations", () => {
    it.each(fixtures)("$name", async ({ input, golden }) => {
      const actual = await runFrozenNativePatchFixture(input);
      const rustExpected = golden.rustExpected;
      if (input.kind === "planner" && rustExpected?.difference === "D-NP-INDEX-ERROR") {
        const planner = actual as any;
        const ts = golden.observation as any;
        expect(planner.outcome).toBe("error");
        expect(planner.error).toMatchObject({ class: "Error", stage: "index" });
        expect(planner.error?.packageIds).toBeUndefined();
        expect(planner.error?.packages).toBeUndefined();
        expect(planner.skipped).toEqual(ts.skipped);
        expect(planner.packsRead).toEqual(ts.packsRead);
        expect(planner.effectiveContentCalls).toEqual(ts.effectiveContentCalls);
        return;
      }
      if (input.kind === "helper-plan-files" && input.corruptBlock) {
        const actualResult = (actual as any).result;
        const tsResult = (golden.observation as any).result;
        expect(actualResult).toEqual({ error: tsResult.error, modes: {}, runFolderExists: false });
        return;
      }
      if (input.kind === "helper-lifecycle" && rustExpected?.difference === "D-NP-ORPHAN") {
        const actualResult = (actual as any).result;
        const expectedResult = { ...(golden.observation as any).result, runFolders: {} };
        expect(relaxHelper({ engine: "ts", result: actualResult })).toEqual(relaxHelper({ engine: "ts", result: expectedResult }));
        return;
      }
      if (input.kind === "helper-lifecycle" && rustExpected?.difference === "D-NP-CANCEL-RELEASED") {
        const actualResult = (actual as any).result;
        const expectedResult = (golden.observation as any).result;
        expect(actualResult.result.started === true || ["started", "unpatched"].includes(actualResult.result.kind)).toBe(true);
        expect({ ...actualResult, result: undefined }).toEqual({ ...expectedResult, result: undefined });
        return;
      }
      if (input.kind === "helper-lifecycle" && rustExpected?.difference === "D-NP-LINUX-EXIT") {
        const actualResult = (actual as any).result;
        expect(actualResult.result.cancellationAcknowledged).toBe(true);
        expect(actualResult.result.started === false || actualResult.result.kind === "failed").toBe(true);
        expect(actualResult.result.message).toMatch(/exited before reporting any state|helper exited with code/);
        expect(actualResult.spawns).toEqual((golden.observation as any).result.spawns);
        return;
      }
      const expected = rustExpected?.expect ?? golden.observation;
      const normalizeEngine = (value: any) => ({ ...value, engine: "ts" });
      const actualForCompare = normalizeEngine(actual as any);
      const expectedForCompare = normalizeEngine(expected as any);
      if (input.kind === "planner") {
        expect(relaxPlanner(actualForCompare)).toEqual(relaxPlanner(expectedForCompare));
      } else if (input.kind === "decoder") {
        expect(relaxDecode(actualForCompare)).toEqual(relaxDecode(expectedForCompare));
      } else {
        expect(relaxHelper(actualForCompare)).toEqual(relaxHelper(expectedForCompare));
      }
    }, 60_000);

  });
});
