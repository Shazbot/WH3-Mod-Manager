// S22-0 goldens of the campaign save read and write at the adapter level: read `text` (JSON.stringify of the parsed
// native state: JS number formatting), campaignKey, warnings, with and without slot-template resources; write
// applied / skipped / output sha256 for the existing edit scenarios; failure texts. Frozen from the current napi path in
// test/fixtures/s22CampaignSaveGolden.json; S22-1 points the `rust` driver at `campaign_save_read` / `campaign_save_write`.
// Regenerate only on purpose: WHMM_WRITE_S22_GOLDENS=1.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeAll, afterAll, describe, expect, it } from "vitest";

import { campaignEditsToJson, readCampaignSaveState, writeCampaignSaveEdits } from "../../src/esfMap/campaignSaveNative";
import { slotTemplateResourceMap } from "../../src/backend/esfMap";
import { getNativeBinding, resetNativeBindingForTests } from "../../src/native/loader";
import {
  legacyReadReply,
  legacySlotTemplateResourceMap,
  type LegacyEsfSaveBinding,
} from "../helpers/legacyEsf/campaignSave";
import { buildSlotTemplateModel, runCommand } from "../helpers/rustEsf";
import { buildMiniCampaignSave, MINI_CAMPAIGN_RESOURCES } from "../helpers/campaignSaveFixture";
import { buildMiniCampaignState } from "../helpers/campaignStateFixture";
import { wrapCompressed } from "../helpers/esfFixture";
import { campaignEditCases, campaignReadCases, sha256 } from "../helpers/nativeGoldenCases";

const GOLDEN_PATH = path.join(__dirname, "..", "fixtures", "s22CampaignSaveGolden.json");
const WRITE = process.env.WHMM_WRITE_S22_GOLDENS === "1";
const binding = getNativeBinding() as unknown as LegacyEsfSaveBinding | undefined;

type ReadRecord =
  | { ok: true; campaignKey: string | null; textLength: number; textSha256: string; warnings: string[]; textContains?: string[] }
  | { ok: false; error: string };
type WriteRecord =
  | { ok: true; applied: string[]; skipped: string[]; sha256: string; size: number; changed: boolean }
  | { ok: false; error: string; outputCreated: boolean };
interface Golden {
  reads: Record<string, ReadRecord>;
  edits: Record<string, WriteRecord>;
  failures: Record<string, string>;
  /** Existing output is replaced on success and left untouched when the codec fails. */
  existingOutput: Record<string, { ok: boolean; outputUntouched: boolean; error?: string }>;
  resourceMaps: Array<{ id: string; rows: Array<{ key: string; resource: string }>; map: Record<string, string> }>;
}

let dir: string;
let counter = 0;
beforeAll(() => {
  dir = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-s22-0-save-"));
});
afterAll(() => {
  fs.rmSync(dir, { recursive: true, force: true });
});
const tempFile = (bytes?: Buffer) => {
  const file = path.join(dir, `f-${counter++}.save`);
  if (bytes) fs.writeFileSync(file, bytes);
  return file;
};
const scrub = (text: string) => text.split(dir).join("<DIR>");
const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** Extra read inputs whose `health` numbers exercise JSON.stringify formatting. */
const HEALTH_CASES: Array<[string, [number, number]]> = [
  ["health:tiny-exponent", [1, 4294967295]],
  ["health:1e-7-band", [1, 1000000000]],
  ["health:zero", [0, 80]],
  ["health:third", [1, 3]],
  ["health:above-max-clamped", [200, 80]],
];
interface ReadInput {
  id: string;
  bytes: Buffer;
  resources: Record<string, string> | undefined;
}
const readInputs = async (): Promise<ReadInput[]> => {
  const cases: ReadInput[] = (await campaignReadCases()).map((c) => ({ id: c.id, bytes: c.bytes, resources: c.resources }));
  for (const [id, soldiers] of HEALTH_CASES)
    cases.push({ id, bytes: buildMiniCampaignSave({ swordsmenSoldiers: soldiers }), resources: undefined });
  cases.push({
    id: "compressed:health:tiny-exponent",
    bytes: await wrapCompressed(buildMiniCampaignSave({ swordsmenSoldiers: [1, 4294967295] })),
    resources: MINI_CAMPAIGN_RESOURCES,
  });
  cases.push({ id: "state:CAMPAIGN_STARTPOS:resources", bytes: buildMiniCampaignState("CAMPAIGN_STARTPOS"), resources: MINI_CAMPAIGN_RESOURCES });
  return cases;
};

// ---- drivers ----
interface Driver {
  name: string;
  read: (file: string, resources: Record<string, string> | undefined) => Promise<{ campaignKey: string | null; text: string; warnings: string[] }>;
  write: (source: string, output: string, edits: unknown) => Promise<{ applied: string[]; skipped: string[] }>;
}
const drivers: Array<Driver | { name: string; note: string }> = [
  {
    name: "typescript adapters (src/esfMap/campaignSaveNative)",
    read: (file, resources) => readCampaignSaveState(file, resources),
    write: (source, output, edits) => writeCampaignSaveEdits(source, output, edits as never),
  },
  {
    name: "frozen oracle (legacyEsf over the napi calls)",
    read: async (file, resources) =>
      legacyReadReply(await binding!.readCampaignStateFile(file, resources ? JSON.stringify(resources) : null)),
    write: async (source, output, edits) =>
      JSON.parse(await binding!.applyCampaignEditsFile(source, output, campaignEditsToJson(edits as never))),
  },
  {
    // `readSaveForMap` hands the resources over as the Buildings model's signature: each case with resources builds a
    // model whose `slot_templates_tables` holds them, the case without passes no signature.
    name: "rust commands (campaign_save_read / campaign_save_write)",
    read: async (file, resources) => {
      const buildingsSignature = resources
        ? await buildSlotTemplateModel(path.join(dir, `model-${counter++}`), resources)
        : undefined;
      return runCommand("campaign_save_read", { filePath: file, ...(buildingsSignature ? { buildingsSignature } : {}) });
    },
    write: (source, output, edits) =>
      runCommand("campaign_save_write", {
        sourcePath: source,
        outputPath: output,
        editsJson: campaignEditsToJson(edits as never),
      }),
  },
];

const record = {
  read: async (driver: Driver, input: ReadInput): Promise<ReadRecord> => {
    try {
      const reply = await driver.read(tempFile(input.bytes), input.resources);
      const out: ReadRecord = {
        ok: true,
        campaignKey: reply.campaignKey,
        textLength: reply.text.length,
        textSha256: sha256(Buffer.from(reply.text, "utf8")),
        warnings: reply.warnings,
      };
      if (input.id.startsWith("health:") || input.id.startsWith("compressed:health:"))
        out.textContains = [...reply.text.matchAll(/"health":[^,}]+/g)].map((m) => m[0]).filter((v, i, a) => a.indexOf(v) === i).sort();
      return out;
    } catch (error) {
      return { ok: false, error: scrub(message(error)) };
    }
  },
  write: async (driver: Driver, bytes: Buffer, edits: unknown): Promise<WriteRecord> => {
    const source = tempFile(bytes);
    const output = tempFile();
    try {
      const result = await driver.write(source, output, edits);
      const out = fs.readFileSync(output);
      return { ok: true, applied: result.applied, skipped: result.skipped, sha256: sha256(out), size: out.length, changed: !out.equals(bytes) };
    } catch (error) {
      return { ok: false, error: scrub(message(error)), outputCreated: fs.existsSync(output) };
    }
  },
};

const failureCases = async (driver: Driver): Promise<Record<string, string>> => {
  const out: Record<string, string> = {};
  const attempt = async (id: string, run: () => Promise<unknown>) => {
    try {
      await run();
      out[id] = "<no error>";
    } catch (error) {
      out[id] = scrub(message(error));
    }
  };
  const plain = buildMiniCampaignSave();
  await attempt("read:missing-file", () => driver.read(path.join(dir, "does-not-exist.save"), undefined));
  await attempt("read:path-is-directory", () => driver.read(dir, undefined));
  await attempt("write:missing-source", () => driver.write(path.join(dir, "does-not-exist.save"), tempFile(), { actions: [] }));
  await attempt("write:output-directory-missing", () =>
    driver.write(tempFile(plain), path.join(dir, "no-such-dir", "out.save"), {
      ownership: { test_region_altdorf: "emp_talabecland" },
      actions: [],
    }),
  );
  return out;
};

/** Existing output: replaced on success, left alone when the codec fails. */
const existingOutputCases = async (driver: Driver): Promise<Golden["existingOutput"]> => {
  const out: Golden["existingOutput"] = {};
  const plain = buildMiniCampaignSave();
  const combined = (await import("../helpers/campaignSaveFixture")).MINI_CAMPAIGN_SCENARIOS.find((s) => s.name === "combined")!.edits;
  for (const [id, source, edits] of [
    ["success-replaces", plain, combined],
    ["codec-failure-leaves-existing", Buffer.from("this is not an esf file at all, really"), { actions: [] }],
  ] as const) {
    const sourceFile = tempFile(source);
    const output = tempFile(Buffer.from("PREVIOUS OUTPUT"));
    const before = fs.readFileSync(output);
    try {
      await driver.write(sourceFile, output, edits);
      out[id] = { ok: true, outputUntouched: fs.readFileSync(output).equals(before) };
    } catch (error) {
      out[id] = { ok: false, outputUntouched: fs.readFileSync(output).equals(before), error: scrub(message(error)) };
    }
  }
  return out;
};

const RESOURCE_MAP_CASES: Golden["resourceMaps"] = [
  {
    id: "lower-case, later row wins, empty key or resource dropped",
    rows: [
      { key: "TPL_Main", resource: "res_main" },
      { key: "", resource: "x" },
      { key: "k", resource: "" },
      { key: "tpl_main", resource: "res_override" },
      { key: "Tpl_\u00c9", resource: "res_e" },
    ],
    map: {},
  },
];

const golden: Golden | undefined = fs.existsSync(GOLDEN_PATH) ? (JSON.parse(fs.readFileSync(GOLDEN_PATH, "utf8")) as Golden) : undefined;
const frozen = drivers[1] as Driver;

describe("S22 campaign save goldens", () => {
  if (WRITE) {
    it.skipIf(!binding)("writes the goldens", async () => {
      const g: Golden = { reads: {}, edits: {}, failures: {}, existingOutput: {}, resourceMaps: [] };
      for (const input of await readInputs()) g.reads[input.id] = await record.read(frozen, input);
      for (const c of await campaignEditCases()) g.edits[c.id] = await record.write(frozen, c.bytes, c.edits);
      g.failures = await failureCases(frozen);
      g.existingOutput = await existingOutputCases(frozen);
      g.resourceMaps = RESOURCE_MAP_CASES.map((c) => ({ ...c, map: legacySlotTemplateResourceMap(c.rows) }));
      fs.writeFileSync(GOLDEN_PATH, JSON.stringify(g, null, 2) + "\n");
    });
    return;
  }

  it("has a golden file", () => {
    expect(golden, "run once with WHMM_WRITE_S22_GOLDENS=1").toBeDefined();
  });

  it("slot template resource map: lower case keys, a later row wins, empty keys and resources dropped", () => {
    for (const c of golden!.resourceMaps) {
      expect(legacySlotTemplateResourceMap(c.rows), c.id).toEqual(c.map);
      expect(slotTemplateResourceMap(c.rows), c.id).toEqual(c.map);
    }
    expect(golden!.resourceMaps[0].map).toEqual({ tpl_main: "res_override", "tpl_\u00e9": "res_e" });
  });

  it("number formatting: JS exponent text appears in the pinned read text, -0 and 1e21 are unreachable", () => {
    const tiny = golden!.reads["health:tiny-exponent"] as Extract<ReadRecord, { ok: true }>;
    // Rust's `f64::to_string` prints 0.000000023283064370807974 here; JSON.stringify prints the exponent form.
    expect(tiny.textContains).toEqual(['"health":100', '"health":2.3283064370807974e-8']);
    const band = golden!.reads["health:1e-7-band"] as Extract<ReadRecord, { ok: true }>;
    expect(band.textContains!.some((t) => /e-7$/.test(t))).toBe(true);
    // health is current / max * 100 clamped to [0, 100] (+0 via max(0.0)); nothing else is a float in the output, so
    // `-0` and `1e21` cannot be produced by any save.
    const clamped = golden!.reads["health:above-max-clamped"] as Extract<ReadRecord, { ok: true }>;
    expect(clamped.textContains).toEqual(['"health":100']);
  });

  describe.skipIf(!binding)("with the addon", () => {
    for (const driver of drivers) {
      describe(driver.name, () => {
        if (!("read" in driver)) {
          it.skip(`runs every case (${driver.note})`, () => undefined);
          return;
        }
        it("reads every input like the golden (text sha256, campaignKey, warnings, with and without resources)", async () => {
          const inputs = await readInputs();
          expect(inputs.map((i) => i.id).sort()).toEqual(Object.keys(golden!.reads).sort());
          for (const input of inputs) expect(await record.read(driver, input), input.id).toEqual(golden!.reads[input.id]);
        });
        it("writes every edit case like the golden (applied, skipped, output sha256, errors)", async () => {
          const cases = await campaignEditCases();
          expect(cases.map((c) => c.id).sort()).toEqual(Object.keys(golden!.edits).sort());
          for (const c of cases) expect(await record.write(driver, c.bytes, c.edits), c.id).toEqual(golden!.edits[c.id]);
        });
        it("failure texts", async () => {
          expect(await failureCases(driver)).toEqual(golden!.failures);
        });
        it("existing output file", async () => {
          expect(await existingOutputCases(driver)).toEqual(golden!.existingOutput);
        });
      });
    }
  });

  describe.skipIf(!!binding)("without the addon", () => {
    afterEach(() => resetNativeBindingForTests());
    it("the adapters throw the addon error", async () => {
      await expect(readCampaignSaveState(tempFile(buildMiniCampaignSave()), undefined)).rejects.toThrow(
        "Reading a campaign save needs the WHMM native addon, which is unavailable",
      );
      await expect(writeCampaignSaveEdits(tempFile(buildMiniCampaignSave()), tempFile(), { actions: [] })).rejects.toThrow(
        "Writing a campaign save needs the WHMM native addon, which is unavailable",
      );
    });
  });
});
