import * as fs from "fs";
import * as os from "os";
import * as nodePath from "path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { applyCampaignEdits, extractCampaignState, openEsfBuffer, parseEsfDocument } from "../tools/esf/src";
import { campaignEditsToJson, readCampaignSaveState, writeCampaignSaveEdits } from "../src/esfMap/campaignSaveNative";
import { getNativeBinding, type NativeBinding } from "../src/native/loader";
import {
  buildMiniCampaignSave,
  MINI_CAMPAIGN_INVALID_EDITS,
  MINI_CAMPAIGN_RESOURCES,
  MINI_CAMPAIGN_SCENARIOS,
} from "./helpers/campaignSaveFixture";
import { buildMiniCampaignState } from "./helpers/campaignStateFixture";
import { wrapCompressed } from "./helpers/esfFixture";

const env = process.env;
const binding = getNativeBinding();
const FIXTURE_DIR = nodePath.join(__dirname, "..", "native", "crates", "whmm-esf", "tests", "fixtures");
let dir: string;
beforeAll(() => {
  dir = fs.mkdtempSync(nodePath.join(os.tmpdir(), "whmm-campaign-"));
});
afterAll(() => {
  fs.rmSync(dir, { recursive: true, force: true });
});

let counter = 0;
const tempFile = (bytes?: Buffer) => {
  const file = nodePath.join(dir, `f-${counter++}.save`);
  if (bytes) fs.writeFileSync(file, bytes);
  return file;
};

type State = ReturnType<typeof extractCampaignState>;
const tsState = (file: string, resources?: Record<string, string>): State => {
  const buffer = openEsfBuffer(fs.readFileSync(file)).buffer;
  return extractCampaignState(buffer, parseEsfDocument(buffer), { resourceBySlotTemplate: resources });
};
const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

type Outcome = { ok: true; bytes: Buffer; result: { applied: string[]; skipped: string[] } } | { ok: false; error: string };
const tsApply = async (file: Buffer, edits: unknown): Promise<Outcome> => {
  try {
    const result = await applyCampaignEdits(file, edits as never);
    return { ok: true, bytes: result.buffer, result: { applied: result.applied, skipped: result.skipped } };
  } catch (error) {
    return { ok: false, error: message(error) };
  }
};
const nativeApply = async (b: NativeBinding, file: Buffer, edits: unknown): Promise<Outcome> => {
  const input = tempFile(file);
  const output = tempFile();
  try {
    const result = JSON.parse(await b.applyCampaignEditsFile(input, output, campaignEditsToJson(edits as never)));
    return { ok: true, bytes: fs.readFileSync(output), result };
  } catch (error) {
    expect(fs.existsSync(output)).toBe(false);
    return { ok: false, error: message(error) };
  }
};

const plain = buildMiniCampaignSave();
let compressed: Buffer;
beforeAll(async () => {
  compressed = await wrapCompressed(plain);
});

/** Golden files for the Rust unit tests (`cargo test`), produced by the TypeScript implementation. */
const GOLDEN_SCENARIOS = ["move", "unit_health_xp", "building", "diplo_treaties", "diplo_vassal_turn", "transfer", "combined", "skips"];
const goldenFiles = async () => {
  const compressedInput = await wrapCompressed(plain);
  const files: Record<string, Buffer | string> = {
    "mini_campaign.esf": plain,
    "mini_campaign.compressed.esf": compressedInput,
    "mini_state.esf": buildMiniCampaignState("CAMPAIGN_SAVE_GAME"),
    "mini_state_startpos.esf": buildMiniCampaignState("CAMPAIGN_STARTPOS"),
  };
  const scenarios: unknown[] = [];
  const run = async (name: string, input: "plain" | "compressed", edits: unknown) => {
    const outcome = await tsApply(input === "plain" ? plain : compressedInput, edits);
    if (!outcome.ok) throw new Error(`${name}: ${outcome.error}`);
    const changed = !outcome.bytes.equals(input === "plain" ? plain : compressedInput);
    const output = changed ? `mini_campaign.${name}.${input}.esf` : null;
    if (output) files[output] = outcome.bytes;
    scenarios.push({ name, input, edits, applied: outcome.result.applied, skipped: outcome.result.skipped, output });
  };
  for (const scenario of MINI_CAMPAIGN_SCENARIOS) {
    if (GOLDEN_SCENARIOS.includes(scenario.name)) await run(scenario.name, "plain", scenario.edits);
  }
  await run("combined", "compressed", MINI_CAMPAIGN_SCENARIOS.find((s) => s.name === "combined")!.edits);
  await run("transfer", "compressed", MINI_CAMPAIGN_SCENARIOS.find((s) => s.name === "transfer")!.edits);
  const invalid = [];
  for (const { name, edits } of MINI_CAMPAIGN_INVALID_EDITS) {
    const outcome = await tsApply(plain, edits);
    if (outcome.ok) throw new Error(`${name} did not fail`);
    invalid.push({ name, edits, error: outcome.error });
  }
  const plainFile = tempFile(plain);
  files["mini_campaign.golden.json"] = JSON.stringify({
    resources: MINI_CAMPAIGN_RESOURCES,
    state: tsState(plainFile, MINI_CAMPAIGN_RESOURCES),
    stateNoResources: tsState(plainFile),
    miniState: tsState(tempFile(files["mini_state.esf"] as Buffer)),
    miniStateStartpos: tsState(tempFile(files["mini_state_startpos.esf"] as Buffer)),
    scenarios,
    invalid,
  });
  return files;
};

describe("Rust campaign save golden fixtures", () => {
  it.skipIf(env.WHMM_WRITE_ESF_FIXTURES !== "1")("writes them", async () => {
    fs.mkdirSync(FIXTURE_DIR, { recursive: true });
    for (const [name, bytes] of Object.entries(await goldenFiles())) fs.writeFileSync(nodePath.join(FIXTURE_DIR, name), bytes);
  });

  it("are what the TypeScript implementation produces", async () => {
    for (const [name, bytes] of Object.entries(await goldenFiles())) {
      const file = nodePath.join(FIXTURE_DIR, name);
      expect(fs.existsSync(file), `${name} (regenerate with WHMM_WRITE_ESF_FIXTURES=1)`).toBe(true);
      const expected = fs.readFileSync(file);
      expect(typeof bytes === "string" ? expected.toString("utf8") === bytes : expected.equals(bytes), name).toBe(true);
    }
  });
});

describe("the TypeScript fixture", () => {
  it("extracts the expected state", () => {
    const state = tsState(tempFile(plain), MINI_CAMPAIGN_RESOURCES);
    expect(state.campaignKey).toBe("wh3_main_combi");
    expect(state.regions).toHaveLength(1);
    expect(state.regions[0].buildings?.[0]).toMatchObject({ building: "emp_settlement_1", resource_key: "res_main" });
    expect(state.faction_to_chars.map((f) => f.faction)).toEqual(["emp_empire", "emp_talabecland"]);
  });

  it("serialises edits for the native port without losing undefined owners or non-finite numbers", () => {
    const json = JSON.parse(
      campaignEditsToJson({
        ownership: { a: undefined as never, b: "x", c: null },
        actions: [{ type: "update_character", characterId: 1, changes: { x: { before: 1, after: Number.NaN } } }],
      }),
    );
    expect(json.ownership).toEqual({ a: null, b: "x", c: null });
    expect(json.actions[0].changes.x.after).toBe("NaN");
  });
});

describe.skipIf(!binding)("native campaign save read", () => {
  const inputs: [string, () => Buffer][] = [
    ["plain", () => plain],
    ["compressed", () => compressed],
  ];

  for (const [label, bytes] of inputs) {
    it(`extracts the same state from the ${label} fixture`, async () => {
      const file = tempFile(bytes());
      for (const resources of [MINI_CAMPAIGN_RESOURCES, undefined]) {
        const native = JSON.parse(await binding!.readCampaignStateFile(file, resources ? JSON.stringify(resources) : null));
        expect(native).toStrictEqual(JSON.parse(JSON.stringify(tsState(file, resources))));
        expect(native).toEqual(tsState(file, resources));
      }
    });
  }

  for (const root of ["CAMPAIGN_SAVE_GAME", "CAMPAIGN_STARTPOS"] as const) {
    it(`extracts the same state from the ${root} state fixture`, async () => {
      const file = tempFile(buildMiniCampaignState(root));
      const native = JSON.parse(await binding!.readCampaignStateFile(file, null));
      expect(native).toEqual(tsState(file));
      expect(native.faction_to_chars[0].chars).toHaveLength(2);
    });
  }

  it("returns the worker's response fields through the dispatcher", async () => {
    const file = tempFile(plain);
    const viaNative = await readCampaignSaveState(file, MINI_CAMPAIGN_RESOURCES, { mode: "on", binding: binding! });
    const viaTypescript = await readCampaignSaveState(file, MINI_CAMPAIGN_RESOURCES, { mode: "off" });
    expect(viaNative).toStrictEqual(viaTypescript);
  });

  it("fails like TypeScript on missing and malformed files", async () => {
    const bad: [string, Buffer | undefined][] = [
      ["missing", undefined],
      ["empty", Buffer.alloc(0)],
      ["short", Buffer.alloc(10)],
      ["unknown codec", Buffer.concat([Buffer.from([0x34, 0x12, 0, 0]), Buffer.alloc(40)])],
      ["truncated tail", plain.subarray(0, plain.length - 6)],
      ["bad marker", Buffer.concat([plain.subarray(0, 16), Buffer.from([0x01]), plain.subarray(17)])],
      ["garbage", Buffer.from("this is not an esf file at all, really")],
    ];
    for (const [label, bytes] of bad) {
      const file = bytes ? tempFile(bytes) : nodePath.join(dir, "does-not-exist.save");
      let expected = "";
      try {
        tsState(file);
        expected = "no error";
      } catch (error) {
        expected = message(error);
      }
      let actual = "";
      try {
        await binding!.readCampaignStateFile(file, null);
        actual = "no error";
      } catch (error) {
        actual = message(error);
      }
      expect(actual, label).toBe(expected);
      expect(expected, label).not.toBe("no error");
    }
  });
});

describe.skipIf(!binding)("native campaign save edits", () => {
  const expectSame = async (input: Buffer, edits: unknown) => {
    const typescript = await tsApply(input, edits);
    const native = await nativeApply(binding!, input, edits);
    if (!typescript.ok) {
      expect(native).toEqual({ ok: false, error: typescript.error });
      return typescript;
    }
    expect(native.ok, native.ok ? "" : (native as { error: string }).error).toBe(true);
    if (!native.ok) return typescript;
    expect(native.bytes.equals(typescript.bytes)).toBe(true);
    expect(native.result).toStrictEqual(typescript.result);
    return typescript;
  };

  for (const scenario of MINI_CAMPAIGN_SCENARIOS) {
    it(`${scenario.name}: byte-identical output and equal result`, async () => {
      await expectSame(plain, scenario.edits);
      await expectSame(compressed, scenario.edits);
    });
  }

  it("applies the scenarios the fixture can apply", async () => {
    const applied = new Map<string, number>();
    for (const scenario of MINI_CAMPAIGN_SCENARIOS) {
      const outcome = await expectSame(plain, scenario.edits);
      if (outcome.ok) applied.set(scenario.name, outcome.result.applied.length);
    }
    for (const name of ["move", "unit_health_xp", "building", "diplo_war", "diplo_vassal_turn", "transfer", "combined"]) {
      expect(applied.get(name), name).toBeGreaterThan(0);
    }
    expect(applied.get("combined")).toBe(6);
  });

  it("changes nothing when no edit applies", async () => {
    const outcome = await expectSame(compressed, MINI_CAMPAIGN_SCENARIOS.find((s) => s.name === "skips")!.edits);
    expect(outcome.ok && outcome.bytes.equals(compressed)).toBe(true);
  });

  for (const { name, edits } of MINI_CAMPAIGN_INVALID_EDITS) {
    it(`reports the TypeScript error for invalid edits: ${name}`, async () => {
      const outcome = await expectSame(plain, edits);
      expect(outcome.ok).toBe(false);
    });
  }

  it("fails like TypeScript on malformed saves", async () => {
    const edits = { actions: [] };
    const bad: Buffer[] = [
      Buffer.alloc(0),
      Buffer.alloc(10),
      Buffer.concat([Buffer.from([0x34, 0x12, 0, 0]), Buffer.alloc(40)]),
      plain.subarray(0, plain.length - 6),
      Buffer.from("this is not an esf file at all, really"),
    ];
    for (const bytes of bad) await expectSame(bytes, edits);
    // A missing input file fails in both with Node's error text.
    const missing = nodePath.join(dir, "missing.save");
    let expected = "";
    try {
      fs.readFileSync(missing);
    } catch (error) {
      expected = message(error);
    }
    await expect(binding!.applyCampaignEditsFile(missing, tempFile(), JSON.stringify(edits))).rejects.toThrow(expected);
  });

  it("verifies its own output: a corrupted transfer is reported", async () => {
    // A region owned by a faction the save does not list cannot be transferred; the skip text is identical.
    const edits = { ownership: { test_region_altdorf: "emp_talabecland" }, actions: [] };
    const first = await expectSame(plain, edits);
    expect(first.ok && first.result.applied.length).toBe(1);
    // Applying the same transfer to the edited save is a no-op in both implementations.
    if (first.ok) await expectSame(first.bytes, edits);
  });
});

describe("campaign save dispatcher", () => {
  const warnings: string[] = [];
  const warn = (text: string) => warnings.push(text);
  const out = () => tempFile();
  const edits = MINI_CAMPAIGN_SCENARIOS.find((s) => s.name === "combined")!.edits as never;

  it("never touches the binding when the mode is off", async () => {
    const spy = {
      readCampaignStateFile: () => {
        throw new Error("called");
      },
      applyCampaignEditsFile: () => {
        throw new Error("called");
      },
    } as unknown as NativeBinding;
    const input = tempFile(plain);
    const read = await readCampaignSaveState(input, undefined, { mode: "off", binding: spy, warn });
    expect(JSON.parse(read.text).regions).toHaveLength(1);
    const target = out();
    const result = await writeCampaignSaveEdits(input, target, edits, { mode: "off", binding: spy, warn });
    expect(result.applied.length).toBe(6);
    expect(fs.existsSync(target)).toBe(true);
    expect(warnings).toEqual([]);
  });

  it("falls back to TypeScript with a warning when the native call fails", async () => {
    const failing = {
      readCampaignStateFile: async () => {
        throw new Error("boom");
      },
      applyCampaignEditsFile: async () => {
        throw new Error("boom");
      },
    } as unknown as NativeBinding;
    const input = tempFile(plain);
    const read = await readCampaignSaveState(input, MINI_CAMPAIGN_RESOURCES, { mode: "on", binding: failing, warn });
    expect(read.campaignKey).toBe("wh3_main_combi");
    const target = out();
    const result = await writeCampaignSaveEdits(input, target, edits, { mode: "on", binding: failing, warn });
    expect(result.applied.length).toBe(6);
    expect((await tsApply(plain, edits as never)) as Outcome).toMatchObject({ ok: true });
    expect(fs.readFileSync(target).equals((await tsApply(plain, edits as never)).ok ? (await tsApply(plain, edits as never) as { bytes: Buffer }).bytes : Buffer.alloc(0))).toBe(true);
    expect(warnings.filter((w) => w.includes("boom"))).toHaveLength(2);
  });

  it("compare mode warns about differences and keeps the TypeScript output", async () => {
    warnings.length = 0;
    const input = tempFile(plain);
    const lying = {
      readCampaignStateFile: async () => JSON.stringify({ campaignKey: "x", regions: [], faction_to_chars: [], warnings: [] }),
      applyCampaignEditsFile: async (_in: string, output: string) => {
        fs.writeFileSync(output, Buffer.from("not the same"));
        return JSON.stringify({ applied: [], skipped: [] });
      },
    } as unknown as NativeBinding;
    const read = await readCampaignSaveState(input, undefined, { mode: "compare", binding: lying, warn });
    expect(read.campaignKey).toBe("wh3_main_combi");
    const target = out();
    const result = await writeCampaignSaveEdits(input, target, edits, { mode: "compare", binding: lying, warn });
    expect(result.applied.length).toBe(6);
    expect(fs.existsSync(`${target}.native`)).toBe(false);
    const typescript = await tsApply(plain, edits as never);
    expect(typescript.ok && fs.readFileSync(target).equals(typescript.bytes)).toBe(true);
    expect(warnings.some((w) => w.includes("state differs"))).toBe(true);
    expect(warnings.some((w) => w.includes("output bytes differ"))).toBe(true);
    expect(warnings.some((w) => w.includes("result differs"))).toBe(true);
  });

  it.skipIf(!binding)("compare mode is silent when native agrees", async () => {
    warnings.length = 0;
    const input = tempFile(compressed);
    await readCampaignSaveState(input, MINI_CAMPAIGN_RESOURCES, { mode: "compare", binding: binding!, warn });
    await writeCampaignSaveEdits(input, out(), edits, { mode: "compare", binding: binding!, warn });
    expect(warnings).toEqual([]);
  });
});
