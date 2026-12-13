// The Rust campaign save read/edit port against golden values frozen from the former TypeScript implementation
// (test/fixtures/campaignSaveNativeGolden.json, native/crates/whmm-esf/tests/fixtures), driven through the
// `campaign_save_read` / `campaign_save_write` backend commands (S22-2: the napi file functions are gone).
import * as fs from "fs";
import * as os from "os";
import * as nodePath from "path";
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { campaignEditsToJson } from "../src/esfMap/campaignEdits";
import { getNativeBinding, requireNativeBinding, resetNativeBindingForTests } from "../src/native/loader";
import { buildSlotTemplateModel, runCommand } from "./helpers/rustEsf";
import { MINI_CAMPAIGN_RESOURCES, MINI_CAMPAIGN_SCENARIOS } from "./helpers/campaignSaveFixture";
import { buildMiniCampaignState } from "./helpers/campaignStateFixture";
import {
  campaignEditCases,
  campaignInputs,
  campaignReadCases,
  REAPPLY_EDITS,
  sha256,
} from "./helpers/nativeGoldenCases";

const env = process.env;
const binding = getNativeBinding();
const FIXTURE_DIR = nodePath.join(__dirname, "..", "native", "crates", "whmm-esf", "tests", "fixtures");
const golden = JSON.parse(
  fs.readFileSync(nodePath.join(__dirname, "fixtures", "campaignSaveNativeGolden.json"), "utf8"),
) as {
  reads: Record<string, { state?: unknown; error?: string }>;
  edits: Record<
    string,
    { ok: boolean; sha256?: string; changed?: boolean; applied?: string[]; skipped?: string[]; error?: string }
  >;
};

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
const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

type Outcome =
  | { ok: true; bytes: Buffer; result: { applied: string[]; skipped: string[] } }
  | { ok: false; error: string };
const nativeApply = async (file: Buffer, edits: unknown): Promise<Outcome> => {
  const input = tempFile(file);
  const output = tempFile();
  try {
    const result = await runCommand<{ applied: string[]; skipped: string[] }>("campaign_save_write", {
      sourcePath: input,
      outputPath: output,
      editsJson: campaignEditsToJson(edits as never),
    });
    return { ok: true, bytes: fs.readFileSync(output), result };
  } catch (error) {
    expect(fs.existsSync(output)).toBe(false);
    return { ok: false, error: message(error) };
  }
};
/** The state the old napi read answered with: `campaign_save_read`'s `text` parsed back, plus its other fields. */
const readState = async (file: string, resources: Record<string, string> | undefined) => {
  const buildingsSignature = resources ? await buildSlotTemplateModel(nodePath.join(dir, `model-${counter++}`), resources) : undefined;
  const reply = await runCommand<{ campaignKey: string | null; text: string; warnings: string[] }>("campaign_save_read", {
    filePath: file,
    ...(buildingsSignature ? { buildingsSignature } : {}),
  });
  return { reply, state: { campaignKey: reply.campaignKey, ...JSON.parse(reply.text), warnings: reply.warnings } };
};
const expectGolden = (id: string, outcome: Outcome, input: Buffer) => {
  const expected = golden.edits[id];
  expect(expected, id).toBeDefined();
  if (!expected.ok) {
    expect(outcome, id).toEqual({ ok: false, error: expected.error });
    return;
  }
  expect(outcome.ok, outcome.ok ? id : `${id}: ${(outcome as { error: string }).error}`).toBe(true);
  if (!outcome.ok) return;
  expect(sha256(outcome.bytes), id).toBe(expected.sha256);
  expect(!outcome.bytes.equals(input), `${id} changed`).toBe(!!expected.changed);
  expect(outcome.result, id).toStrictEqual({ applied: expected.applied, skipped: expected.skipped });
};

describe("Rust campaign save fixture inputs", () => {
  it.skipIf(env.WHMM_WRITE_ESF_FIXTURES !== "1")("writes them", async () => {
    // Only the input saves; the expected outputs (mini_campaign.*.esf, mini_campaign.golden.json) are frozen.
    const { plain, compressed } = await campaignInputs();
    fs.mkdirSync(FIXTURE_DIR, { recursive: true });
    fs.writeFileSync(nodePath.join(FIXTURE_DIR, "mini_campaign.esf"), plain);
    fs.writeFileSync(nodePath.join(FIXTURE_DIR, "mini_campaign.compressed.esf"), compressed);
    fs.writeFileSync(nodePath.join(FIXTURE_DIR, "mini_state.esf"), buildMiniCampaignState("CAMPAIGN_SAVE_GAME"));
    fs.writeFileSync(
      nodePath.join(FIXTURE_DIR, "mini_state_startpos.esf"),
      buildMiniCampaignState("CAMPAIGN_STARTPOS"),
    );
  });

  it("are what the fixture builders produce", async () => {
    const { plain, compressed } = await campaignInputs();
    const files: Record<string, Buffer> = {
      "mini_campaign.esf": plain,
      "mini_campaign.compressed.esf": compressed,
      "mini_state.esf": buildMiniCampaignState("CAMPAIGN_SAVE_GAME"),
      "mini_state_startpos.esf": buildMiniCampaignState("CAMPAIGN_STARTPOS"),
    };
    for (const [name, bytes] of Object.entries(files)) {
      const file = nodePath.join(FIXTURE_DIR, name);
      expect(fs.existsSync(file), `${name} (regenerate with WHMM_WRITE_ESF_FIXTURES=1)`).toBe(true);
      expect(fs.readFileSync(file).equals(bytes), name).toBe(true);
    }
  });
});

describe("campaign save edits JSON", () => {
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
  it("extracts the golden state from every fixture", async () => {
    for (const c of await campaignReadCases()) {
      const expected = golden.reads[c.id];
      expect(expected, c.id).toBeDefined();
      const file = tempFile(c.bytes);
      let actual: { state?: unknown; error?: string };
      try {
        actual = { state: (await readState(file, c.resources)).state };
      } catch (error) {
        actual = { error: message(error) };
      }
      expect(actual, c.id).toEqual(expected);
    }
  });

  it("fixture state has the expected shape", async () => {
    const file = tempFile((await campaignInputs()).plain);
    const { state } = await readState(file, MINI_CAMPAIGN_RESOURCES);
    expect(state.campaignKey).toBe("wh3_main_combi");
    expect(state.regions).toHaveLength(1);
    expect(state.regions[0].buildings?.[0]).toMatchObject({ building: "emp_settlement_1", resource_key: "res_main" });
    expect(state.faction_to_chars.map((f: { faction: string }) => f.faction)).toEqual([
      "emp_empire",
      "emp_talabecland",
    ]);
    for (const root of ["CAMPAIGN_SAVE_GAME", "CAMPAIGN_STARTPOS"]) {
      expect(
        (golden.reads[`state:${root}`].state as { faction_to_chars: { chars: unknown[] }[] }).faction_to_chars[0].chars,
      ).toHaveLength(2);
    }
  });

  it("returns the worker's response fields", async () => {
    const file = tempFile((await campaignInputs()).plain);
    const state = golden.reads["plain:resources"].state as {
      campaignKey: string | null;
      regions: unknown;
      faction_to_chars: unknown;
      warnings: string[];
    };
    const result = (await readState(file, MINI_CAMPAIGN_RESOURCES)).reply;
    expect(result).toStrictEqual({
      campaignKey: state.campaignKey,
      text: JSON.stringify({ regions: state.regions, faction_to_chars: state.faction_to_chars }),
      warnings: state.warnings,
    });
  });

  it("fails on a missing file with Node's error text", async () => {
    const missing = nodePath.join(dir, "does-not-exist.save");
    let expected = "";
    try {
      fs.readFileSync(missing);
    } catch (error) {
      expected = message(error);
    }
    await expect(readState(missing, undefined)).rejects.toThrow(expected);
  });
});

describe.skipIf(!binding)("native campaign save edits", () => {
  it("matches the golden output bytes, applied and skipped lists for every scenario and malformed input", async () => {
    for (const c of await campaignEditCases())
      expectGolden(c.id, await nativeApply(c.bytes, c.edits), c.bytes);
  });

  it("applies the scenarios the fixture can apply", async () => {
    for (const name of [
      "move",
      "unit_health_xp",
      "building",
      "diplo_war",
      "diplo_vassal_turn",
      "transfer",
      "combined",
    ]) {
      expect(golden.edits[`${name}:plain`].applied!.length, name).toBeGreaterThan(0);
    }
    expect(golden.edits["combined:plain"].applied).toHaveLength(6);
    expect(MINI_CAMPAIGN_SCENARIOS.length).toBeGreaterThan(7);
  });

  it("changes nothing when no edit applies", async () => {
    const { compressed } = await campaignInputs();
    const edits = MINI_CAMPAIGN_SCENARIOS.find((s) => s.name === "skips")!.edits;
    const outcome = await nativeApply(compressed, edits);
    expect(outcome.ok && outcome.bytes.equals(compressed)).toBe(true);
  });

  it("matches the Rust golden scenarios", async () => {
    const rust = JSON.parse(fs.readFileSync(nodePath.join(FIXTURE_DIR, "mini_campaign.golden.json"), "utf8")) as {
      scenarios: {
        name: string;
        input: "plain" | "compressed";
        edits: unknown;
        applied: string[];
        skipped: string[];
        output: string | null;
      }[];
      invalid: { name: string; edits: unknown; error: string }[];
    };
    const { plain, compressed } = await campaignInputs();
    for (const s of rust.scenarios) {
      const input = s.input === "plain" ? plain : compressed;
      const outcome = await nativeApply(input, s.edits);
      expect(outcome.ok, s.name).toBe(true);
      if (!outcome.ok) continue;
      expect(outcome.result, s.name).toEqual({ applied: s.applied, skipped: s.skipped });
      const expected = s.output ? fs.readFileSync(nodePath.join(FIXTURE_DIR, s.output)) : input;
      expect(outcome.bytes.equals(expected), s.name).toBe(true);
    }
    for (const bad of rust.invalid)
      expect(await nativeApply(plain, bad.edits), bad.name).toEqual({ ok: false, error: bad.error });
  });

  it("fails on a missing input file with Node's error text", async () => {
    const missing = nodePath.join(dir, "missing.save");
    let expected = "";
    try {
      fs.readFileSync(missing);
    } catch (error) {
      expected = message(error);
    }
    await expect(
      runCommand("campaign_save_write", { sourcePath: missing, outputPath: tempFile(), editsJson: JSON.stringify({ actions: [] }) }),
    ).rejects.toThrow(expected);
  });

  it("verifies its own output: a transfer applies once and is a no-op the second time", async () => {
    const { plain } = await campaignInputs();
    const first = await nativeApply(plain, REAPPLY_EDITS);
    expectGolden("reapply:1", first, plain);
    expect(first.ok && first.result.applied.length).toBe(1);
    if (first.ok) expectGolden("reapply:2", await nativeApply(first.bytes, REAPPLY_EDITS), first.bytes);
  });

  it("runs through the command with the adapter's edits JSON", async () => {
    const { plain } = await campaignInputs();
    const edits = MINI_CAMPAIGN_SCENARIOS.find((s) => s.name === "combined")!.edits as never;
    const target = tempFile();
    const result = await runCommand("campaign_save_write", {
      sourcePath: tempFile(plain),
      outputPath: target,
      editsJson: campaignEditsToJson(edits),
    });
    expect(result).toStrictEqual({
      applied: golden.edits["combined:plain"].applied,
      skipped: golden.edits["combined:plain"].skipped,
    });
    expect(sha256(fs.readFileSync(target))).toBe(golden.edits["combined:plain"].sha256);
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

  it("the campaign save adapters surface it before calling the backend", () => {
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    expect(() => requireNativeBinding("Reading a campaign save")).toThrow(
      "Reading a campaign save needs the WHMM native addon, which is unavailable: disabled by WHMM_NATIVE=off",
    );
    expect(() => requireNativeBinding("Writing a campaign save")).toThrow(
      "Writing a campaign save needs the WHMM native addon",
    );
  });
});
