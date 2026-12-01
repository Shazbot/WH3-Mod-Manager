// The Rust faction removal port against golden values frozen from the former TypeScript implementation
// (test/fixtures/esfNativeGolden.json, native/crates/whmm-esf/tests/fixtures).
import * as fs from "fs";
import * as os from "os";
import * as nodePath from "path";
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { removeStartposFactions } from "../src/mixerStartpos/removal";
import { getNativeBinding, requireNativeBinding, resetNativeBindingForTests } from "../src/native/loader";
import { buildMiniStartpos, wrapCompressed } from "./helpers/esfFixture";
import { removalCases, sha256, type RemovalOptions } from "./helpers/nativeGoldenCases";

const env = process.env;
const binding = getNativeBinding();
let dir: string;
const FIXTURE_DIR = nodePath.join(__dirname, "..", "native", "crates", "whmm-esf", "tests", "fixtures");
const golden = JSON.parse(fs.readFileSync(nodePath.join(__dirname, "fixtures", "esfNativeGolden.json"), "utf8")) as {
  removal: Record<string, { ok: boolean; sha256?: string; report?: unknown; error?: string }>;
  roundTripOuterSha256: string;
};

beforeAll(() => {
  dir = fs.mkdtempSync(nodePath.join(os.tmpdir(), "whmm-esf-"));
});
afterAll(() => {
  fs.rmSync(dir, { recursive: true, force: true });
});

type Outcome = { ok: true; bytes: Buffer; report: Record<string, unknown> } | { ok: false; error: string };

let counter = 0;
const runNative = async (file: Buffer, keys: string[], options: RemovalOptions): Promise<Outcome> => {
  const input = nodePath.join(dir, `in-${counter}.esf`);
  const output = nodePath.join(dir, `out-${counter++}.esf`);
  fs.writeFileSync(input, file);
  try {
    const report = await binding!.removeFactionsFromStartposFile(input, output, keys, options);
    return { ok: true, bytes: fs.readFileSync(output), report: report as unknown as Record<string, unknown> };
  } catch (error) {
    expect(fs.existsSync(output)).toBe(false);
    return { ok: false, error: (error as Error).message };
  }
};

const success = async (file: Buffer, keys: string[], options: RemovalOptions) => {
  const outcome = await runNative(file, keys, options);
  if (!outcome.ok) throw new Error(`expected success, failed with: ${outcome.error}`);
  return outcome;
};

const fixtureRequest = ["faction_00", "faction_06", "faction_07", "faction_09"];

describe("Rust faction removal fixture inputs", () => {
  it.skipIf(env.WHMM_WRITE_ESF_FIXTURES !== "1")("writes them", async () => {
    // Only the inputs; the expected outputs (mini_removed*.esf, mini_transfer_removed.esf) are frozen.
    const mini = buildMiniStartpos();
    fs.mkdirSync(FIXTURE_DIR, { recursive: true });
    fs.writeFileSync(nodePath.join(FIXTURE_DIR, "mini_startpos.esf"), mini.inner);
    fs.writeFileSync(nodePath.join(FIXTURE_DIR, "mini_startpos.compressed.esf"), await wrapCompressed(mini.inner));
  });

  it("are what the fixture builders produce", async () => {
    const mini = buildMiniStartpos();
    const files = { "mini_startpos.esf": mini.inner, "mini_startpos.compressed.esf": await wrapCompressed(mini.inner) };
    for (const [name, bytes] of Object.entries(files)) {
      const file = nodePath.join(FIXTURE_DIR, name);
      expect(fs.existsSync(file), `${name} (regenerate with WHMM_WRITE_ESF_FIXTURES=1)`).toBe(true);
      expect(fs.readFileSync(file).equals(bytes), name).toBe(true);
    }
  });
});

describe.skipIf(!binding)("native ESF faction removal", () => {
  const mini = buildMiniStartpos();
  const keep = { keepRegionOwners: true };

  it("matches the golden bytes, report and error text for every case", async () => {
    const cases = await removalCases();
    expect(cases.length).toBe(Object.keys(golden.removal).length);
    for (const c of cases) {
      const expected = golden.removal[c.id];
      expect(expected, c.id).toBeDefined();
      const actual = await runNative(c.bytes, c.keys, c.options);
      if (!expected.ok) {
        expect(actual, c.id).toEqual({ ok: false, error: expected.error });
        continue;
      }
      expect(actual.ok, c.id).toBe(true);
      if (!actual.ok) continue;
      expect(sha256(actual.bytes), c.id).toBe(expected.sha256);
      expect(actual.report, c.id).toEqual(expected.report);
    }
  });

  it("matches the Rust golden outputs", async () => {
    const compressed = await wrapCompressed(mini.inner);
    const read = (name: string) => fs.readFileSync(nodePath.join(FIXTURE_DIR, name));
    const options = { keepRegionOwners: true };
    expect((await success(mini.inner, fixtureRequest, options)).bytes.equals(read("mini_removed.esf"))).toBe(true);
    expect(
      (await success(compressed, fixtureRequest.slice(1), options)).bytes.equals(read("mini_removed.compressed.esf")),
    ).toBe(true);
    const transfer = await success(mini.inner, ["faction_00", "faction_05"], {
      keepRegionOwners: false,
      transfers: { faction_00: "faction_01" },
    });
    expect(transfer.bytes.equals(read("mini_transfer_removed.esf"))).toBe(true);
  });

  describe("reports", () => {
    it("removes one faction", async () => {
      expect((await success(mini.inner, [mini.freeKeys[2]], keep)).report.removedKeys).toEqual([mini.freeKeys[2]]);
    });

    it("removes several factions", async () => {
      const keys = [mini.freeKeys[0], mini.freeKeys[3], mini.freeKeys[5], mini.freeKeys[7]];
      const report = (await success(mini.inner, keys, keep)).report;
      expect(report.factionsBefore).toBe(12);
      expect(report.factionsAfter).toBe(8);
      expect(report.keptRegionOwners).toEqual([]);
      expect(report).toMatchObject({
        historicalMapsRemoved: 4,
        familyRemoved: 1,
        namesRemoved: 1,
        pairsRemoved: (13 * 12) / 2 - (9 * 8) / 2,
        beliefsRemoved: 2,
      });
    });

    it("keeps region owners when asked and lists them", async () => {
      const keys = [mini.regionOwners[0], mini.freeKeys[4], mini.regionOwners[2]];
      const report = (await success(mini.inner, keys, keep)).report;
      expect(report.keptRegionOwners).toEqual([mini.regionOwners[0], mini.regionOwners[2]]);
      expect(report.removedKeys).toEqual([mini.freeKeys[4]]);
    });

    it("transfers regions, AI ownership and rows to a surviving faction", async () => {
      const options = { keepRegionOwners: false, transfers: { [mini.regionOwners[0]]: mini.regionOwners[1] } };
      const report = (await success(mini.inner, [mini.regionOwners[0], mini.freeKeys[6]], options)).report;
      expect(report.regionReferencesTransferred as number).toBeGreaterThan(0);
      expect(report).toMatchObject({ charactersRemoved: 1, unitsRemoved: 1, familyRemoved: 1, namesRemoved: 1 });
      expect(report.transfers).toEqual(options.transfers);
    });

    it("keeps duplicate and unknown keys in the report", async () => {
      const report = (await success(mini.inner, [mini.freeKeys[1], "no_such_faction", mini.freeKeys[1]], keep)).report;
      expect(report.absentKeys).toEqual(["no_such_faction"]);
      expect(report.requested).toEqual([mini.freeKeys[1], "no_such_faction"]);
    });

    it("repacks compressed input with a valid LZMA stream", async () => {
      const outcome = await success(await wrapCompressed(mini.inner), [mini.freeKeys[1], mini.freeKeys[6]], keep);
      expect(outcome.bytes.length).toBeGreaterThan(0);
    });
  });

  describe("worker entry point", () => {
    it("writes the golden file and result", async () => {
      const input = nodePath.join(dir, "worker-in.esf");
      const output = nodePath.join(dir, "worker-out.esf");
      fs.writeFileSync(input, mini.inner);
      const keys = [mini.regionOwners[0], mini.freeKeys[3], mini.freeKeys[5]];
      const result = await removeStartposFactions({ inputPath: input, outputPath: output, keys });
      const expected = golden.removal.worker;
      expect(sha256(fs.readFileSync(output))).toBe(expected.sha256);
      const report = expected.report as { removedKeys: string[]; keptRegionOwners: string[] };
      expect(result).toEqual({ removedCount: report.removedKeys.length, keptRegionOwners: report.keptRegionOwners });
    });

    it("rejects with the native error when nothing can be removed", async () => {
      const input = nodePath.join(dir, "both-in.esf");
      fs.writeFileSync(input, mini.inner);
      await expect(
        removeStartposFactions({ inputPath: input, outputPath: nodePath.join(dir, "both-out.esf"), keys: ["nope"] }),
      ).rejects.toThrow("None of the requested factions are present.");
    });
  });

  describe("round trip", () => {
    it("rebuilds the unchanged tree and repacks to the golden bytes", async () => {
      const outer = await wrapCompressed(mini.inner);
      const input = nodePath.join(dir, "rt-in.esf");
      fs.writeFileSync(input, outer);
      const result = await binding!.roundTripEsfFile(
        input,
        nodePath.join(dir, "rt.inner"),
        nodePath.join(dir, "rt.outer"),
      );
      expect(result.wasCompressed).toBe(true);
      expect(fs.readFileSync(nodePath.join(dir, "rt.inner")).equals(mini.inner)).toBe(true);
      expect(sha256(fs.readFileSync(nodePath.join(dir, "rt.outer")))).toBe(golden.roundTripOuterSha256);
    });
  });
});

describe("without the native addon", () => {
  const previous = env.WHMM_NATIVE;
  afterEach(() => {
    if (previous === undefined) delete env.WHMM_NATIVE;
    else env.WHMM_NATIVE = previous;
    resetNativeBindingForTests();
  });

  it("requireNativeBinding throws a clear error with WHMM_NATIVE=off", () => {
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    expect(() => requireNativeBinding("Testing")).toThrow(
      "Testing needs the WHMM native addon, which is unavailable: disabled by WHMM_NATIVE=off. Run yarn build:native.",
    );
  });

  it("the startpos faction removal entry point surfaces it", async () => {
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    await expect(removeStartposFactions({ inputPath: "in.esf", outputPath: "out.esf", keys: ["a"] })).rejects.toThrow(
      "Removing factions from the startpos needs the WHMM native addon, which is unavailable: disabled by WHMM_NATIVE=off",
    );
  });
});
