import * as fs from "fs";
import * as os from "os";
import * as nodePath from "path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { removeFactionsFromStartpos } from "../tools/esf/src/edit/removeFactionsFromStartpos";
import { openEsfBuffer } from "../tools/esf/src/esf/compressed";
import { removeStartposFactions } from "../src/mixerStartpos/removal";
import { getNativeBinding } from "../src/native";
import { buildMiniStartpos, wrapCompressed, type MiniStartposOptions } from "./helpers/esfFixture";

const env = process.env;
const binding = getNativeBinding();
let dir: string;
const FIXTURE_DIR = nodePath.join(__dirname, "..", "native", "crates", "whmm-esf", "tests", "fixtures");

beforeAll(() => {
  dir = fs.mkdtempSync(nodePath.join(os.tmpdir(), "whmm-esf-"));
});
afterAll(() => {
  fs.rmSync(dir, { recursive: true, force: true });
});

type Options = { keepRegionOwners: boolean; transfers?: Record<string, string> };
type Outcome = { ok: true; bytes: Buffer; report: unknown } | { ok: false; error: string };

const runTypescript = async (file: Buffer, keys: string[], options: Options): Promise<Outcome> => {
  try {
    const { buffer, report } = await removeFactionsFromStartpos(file, keys, options);
    return { ok: true, bytes: buffer, report };
  } catch (error) {
    return { ok: false, error: (error as Error).message };
  }
};

let counter = 0;
const runNative = async (file: Buffer, keys: string[], options: Options): Promise<Outcome> => {
  const input = nodePath.join(dir, `in-${counter}.esf`);
  const output = nodePath.join(dir, `out-${counter++}.esf`);
  fs.writeFileSync(input, file);
  try {
    const report = await binding!.removeFactionsFromStartposFile(input, output, keys, options);
    return { ok: true, bytes: fs.readFileSync(output), report };
  } catch (error) {
    expect(fs.existsSync(output)).toBe(false);
    return { ok: false, error: (error as Error).message };
  }
};

/** Runs both implementations and asserts identical bytes and report (or the identical error text). */
const expectSame = async (file: Buffer, keys: string[], options: Options): Promise<Outcome> => {
  const typescript = await runTypescript(file, keys, options);
  const native = await runNative(file, keys, options);
  if (!typescript.ok) {
    expect(native).toEqual({ ok: false, error: typescript.error });
    return typescript;
  }
  expect(native.ok).toBe(true);
  if (!native.ok) throw new Error(native.error);
  expect(native.bytes.equals(typescript.bytes)).toBe(true);
  expect(native.report).toEqual(typescript.report);
  return typescript;
};

/** `expectSame` for inputs TypeScript accepts: the shared outcome must be a success. */
const expectSuccess = async (file: Buffer, keys: string[], options: Options) => {
  const outcome = await expectSame(file, keys, options);
  if (!outcome.ok) throw new Error(`expected success, both failed with: ${outcome.error}`);
  return outcome;
};

/** Golden files for the Rust unit tests (`cargo test`), produced by the TypeScript implementation. */
const goldenFixtures = async () => {
  const mini = buildMiniStartpos();
  const compressed = await wrapCompressed(mini.inner);
  const options = { keepRegionOwners: true };
  const request = ["faction_00", "faction_06", "faction_07", "faction_09"];
  return {
    "mini_startpos.esf": mini.inner,
    "mini_startpos.compressed.esf": compressed,
    "mini_removed.esf": (await removeFactionsFromStartpos(mini.inner, request, options)).buffer,
    "mini_removed.compressed.esf": (await removeFactionsFromStartpos(compressed, request.slice(1), options)).buffer,
    "mini_transfer_removed.esf": (
      await removeFactionsFromStartpos(mini.inner, ["faction_00", "faction_05"], {
        keepRegionOwners: false,
        transfers: { faction_00: "faction_01" },
      })
    ).buffer,
  };
};

describe("Rust golden fixtures", () => {
  it.skipIf(env.WHMM_WRITE_ESF_FIXTURES !== "1")("writes them", async () => {
    fs.mkdirSync(FIXTURE_DIR, { recursive: true });
    for (const [name, bytes] of Object.entries(await goldenFixtures())) fs.writeFileSync(nodePath.join(FIXTURE_DIR, name), bytes);
  });

  it("are what the TypeScript implementation produces", async () => {
    for (const [name, bytes] of Object.entries(await goldenFixtures())) {
      const file = nodePath.join(FIXTURE_DIR, name);
      expect(fs.existsSync(file), `${name} (regenerate with WHMM_WRITE_ESF_FIXTURES=1)`).toBe(true);
      expect(fs.readFileSync(file).equals(bytes), name).toBe(true);
    }
  });
});

describe.skipIf(!binding)("native ESF faction removal", () => {
  const mini = buildMiniStartpos();
  const keep = { keepRegionOwners: true };
  const noKeep = { keepRegionOwners: false };

  describe("uncompressed input", () => {
    it("removes one faction", async () => {
      const outcome = await expectSuccess(mini.inner, [mini.freeKeys[2]], keep);
      expect((outcome.report as { removedKeys: string[] }).removedKeys).toEqual([mini.freeKeys[2]]);
    });

    it("removes several factions", async () => {
      const keys = [mini.freeKeys[0], mini.freeKeys[3], mini.freeKeys[5], mini.freeKeys[7]];
      const outcome = await expectSuccess(mini.inner, keys, keep);
      const report = outcome.report as Record<string, unknown>;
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
      const outcome = await expectSuccess(mini.inner, keys, keep);
      const report = outcome.report as { keptRegionOwners: string[]; removedKeys: string[] };
      expect(report.keptRegionOwners).toEqual([mini.regionOwners[0], mini.regionOwners[2]]);
      expect(report.removedKeys).toEqual([mini.freeKeys[4]]);
    });

    it("transfers regions, AI ownership and rows to a surviving faction", async () => {
      const options = { keepRegionOwners: false, transfers: { [mini.regionOwners[0]]: mini.regionOwners[1] } };
      const outcome = await expectSuccess(mini.inner, [mini.regionOwners[0], mini.freeKeys[6]], options);
      const report = outcome.report as Record<string, unknown>;
      expect(report.regionReferencesTransferred).toBeGreaterThan(0);
      expect(report).toMatchObject({ charactersRemoved: 1, unitsRemoved: 1, familyRemoved: 1, namesRemoved: 1 });
      expect(report.transfers).toEqual(options.transfers);
    });

    it("removes region owners without keeping them when a transfer exists", async () => {
      const transfers = Object.fromEntries(mini.regionOwners.slice(0, 2).map((k) => [k, mini.regionOwners[3]]));
      await expectSuccess(mini.inner, mini.regionOwners.slice(0, 2), { keepRegionOwners: false, transfers });
    });

    it("keeps duplicate and unknown keys in the report like TypeScript", async () => {
      const outcome = await expectSuccess(mini.inner, [mini.freeKeys[1], "no_such_faction", mini.freeKeys[1]], keep);
      const report = outcome.report as { absentKeys: string[]; requested: string[] };
      expect(report.absentKeys).toEqual(["no_such_faction"]);
      expect(report.requested).toEqual([mini.freeKeys[1], "no_such_faction"]);
    });

    it("removes the maximum free set", async () => {
      await expectSuccess(mini.inner, mini.freeKeys, keep);
    });
  });

  describe("compressed input", () => {
    it("repacks with a byte-identical LZMA stream", async () => {
      const outer = await wrapCompressed(mini.inner);
      expect(openEsfBuffer(outer).wasCompressed).toBe(true);
      const outcome = await expectSuccess(outer, [mini.freeKeys[1], mini.freeKeys[6]], keep);
      expect(outcome.bytes.length).toBeGreaterThan(0);
    });
  });

  describe("errors match the TypeScript text", () => {
    const failing = async (file: Buffer, keys: string[], options: Options, message: string | RegExp) => {
      const outcome = await expectSame(file, keys, options);
      expect(outcome.ok).toBe(false);
      if (!outcome.ok) expect(outcome.error).toMatch(message);
    };

    it("no factions left after keeping region owners", async () => {
      await failing(mini.inner, [mini.regionOwners[0]], keep, "No removable factions remain after keeping region owners.");
    });
    it("none of the requested factions present", async () => {
      await failing(mini.inner, ["unknown_key"], keep, "None of the requested factions are present.");
    });
    it("region owner without a transfer", async () => {
      await failing(mini.inner, [mini.regionOwners[1]], noKeep, `Region of ${mini.regionOwners[1]} requires a surviving transfer recipient.`);
    });
    it("transfer to a faction that is removed", async () => {
      const transfers = { [mini.regionOwners[1]]: mini.freeKeys[0] };
      await failing(mini.inner, [mini.regionOwners[1], mini.freeKeys[0]], { keepRegionOwners: false, transfers }, /requires a surviving transfer recipient|Invalid AI owner transfer/);
    });
    it("invalid AI owner transfer", async () => {
      const transfers = { [mini.freeKeys[0]]: "nobody" };
      await failing(mini.inner, [mini.freeKeys[0]], { keepRegionOwners: true, transfers }, `Invalid AI owner transfer ${mini.freeKeys[0]} -> nobody.`);
    });
    it("a removed faction that survivors still reference", async () => {
      const dangling = buildMiniStartpos({ danglingReference: "faction_08" });
      await failing(dangling.inner, ["faction_08"], keep, /^Unresolved reference to faction_08: CAMPAIGN_STARTPOS\/FACTION_ARRAY\/FACTION$/);
    });
    for (const name of ["FACTION_ARRAY", "CAI_WORLD_FACTIONS", "CAI_WORLD_UNITS", "CAI_INTERFACE_MANAGERS", "DIPLOMACY_MANAGER", "CAI_INFLUENCE_MAP_MANAGER"]) {
      it(`${name} missing`, async () => {
        const file = buildMiniStartpos({ omit: [name] }).inner;
        await failing(file, [mini.freeKeys[2]], keep, /./);
      });
    }
    it("a faction-indexed record with the wrong row count", async () => {
      await failing(buildMiniStartpos({ omit: ["FACTION_TARGETS"] }).inner, [mini.freeKeys[2]], keep, "No explicit faction-ID rows found for FACTION_TARGETS.");
    });
    describe("damaged compressed blocks", () => {
      const keys = [mini.freeKeys[2]];
      it("declared size larger than the stream", async () => {
        await failing(await wrapCompressed(mini.inner, { declaredSize: mini.inner.length + 10 }), keys, keep, /./);
      });
      it("declared size smaller than the stream", async () => {
        await failing(await wrapCompressed(mini.inner, { declaredSize: mini.inner.length - 10 }), keys, keep, /./);
      });
      it("truncated stream", async () => {
        const probe = await wrapCompressed(mini.inner);
        const stream = openEsfBuffer(probe).buffer; // the inner file; any bytes that are not LZMA also work
        expect(stream.length).toBeGreaterThan(0);
        await failing(await wrapCompressed(mini.inner, { stream: Buffer.from([1, 2, 3, 4, 5, 6]) }), keys, keep, /./);
      });
      it("LZ4 and Zstd properties", async () => {
        await failing(await wrapCompressed(mini.inner, { props: Buffer.from([0x04, 0x22, 0x4d, 0x18, 0]) }), keys, keep, /lz4/);
        await failing(await wrapCompressed(mini.inner, { props: Buffer.from([0x28, 0xb5, 0x2f, 0xfd, 0]) }), keys, keep, /zstd/);
      });
      it("unrecognised and short properties", async () => {
        await failing(await wrapCompressed(mini.inner, { props: Buffer.from([1, 2, 3, 4, 5]) }), keys, keep, /Unrecognised compression format \(properties 0102030405\)/);
        await failing(await wrapCompressed(mini.inner, { props: Buffer.from([0x5d, 0, 0, 4]) }), keys, keep, /Unexpected LZMA properties length 4; expected 5\./);
      });
    });
    it("input shorter than a header", async () => {
      await failing(Buffer.from([1, 2, 3]), ["a"], keep, "Invalid ESF file: expected at least 16 bytes.");
    });
    it("bad string table offset", async () => {
      const broken = Buffer.from(mini.inner);
      broken.writeUInt32LE(broken.length + 100, 12);
      await failing(broken, ["a"], keep, /^Invalid CAAB string table offset /);
    });
    it("truncated file", async () => {
      await failing(mini.inner.subarray(0, mini.inner.length - 9), ["a"], keep, /./);
    });
    it("unsupported node marker", async () => {
      const broken = Buffer.from(mini.inner);
      broken[16 + 8] = 0x30;
      await failing(broken, ["a"], keep, /./);
    });
    it("every byte flip near the start of the node section reports the same error", async () => {
      for (let at = 16; at < 120; at += 3) {
        const broken = Buffer.from(mini.inner);
        broken[at] ^= 0x55;
        const typescript = await runTypescript(broken, [mini.freeKeys[2]], keep);
        const native = await runNative(broken, [mini.freeKeys[2]], keep);
        if (!typescript.ok) expect(native, `byte ${at}`).toEqual(typescript);
        else expect(native.ok && native.bytes.equals(typescript.bytes), `byte ${at}`).toBe(true);
      }
    });
  });

  describe("worker entry point", () => {
    const request = (inputPath: string, outputPath: string, keys: string[]) => ({ inputPath, outputPath, keys });

    for (const mode of ["on", "off", "compare"] as const) {
      it(`mode ${mode} writes the same file and result`, async () => {
        const input = nodePath.join(dir, `worker-in-${mode}.esf`);
        const output = nodePath.join(dir, `worker-out-${mode}.esf`);
        fs.writeFileSync(input, mini.inner);
        const warnings: string[] = [];
        const keys = [mini.regionOwners[0], mini.freeKeys[3], mini.freeKeys[5]];
        const result = await removeStartposFactions(request(input, output, keys), {
          mode,
          binding,
          warn: (message) => warnings.push(message),
        });
        const reference = await removeFactionsFromStartpos(mini.inner, keys, { keepRegionOwners: true });
        expect(fs.readFileSync(output).equals(reference.buffer)).toBe(true);
        expect(result).toEqual({
          removedCount: reference.report.removedKeys.length,
          keptRegionOwners: reference.report.keptRegionOwners,
        });
        expect(warnings).toEqual([]);
        expect(fs.existsSync(`${output}.native`)).toBe(false);
      });
    }

    it("falls back to TypeScript when the native call fails", async () => {
      const input = nodePath.join(dir, "fallback-in.esf");
      const output = nodePath.join(dir, "fallback-out.esf");
      fs.writeFileSync(input, mini.inner);
      const warnings: string[] = [];
      const failingBinding = {
        removeFactionsFromStartposFile: () => Promise.reject(new Error("boom")),
      } as unknown as NonNullable<typeof binding>;
      const result = await removeStartposFactions(request(input, output, [mini.freeKeys[1]]), {
        mode: "on",
        binding: failingBinding,
        warn: (message) => warnings.push(message),
      });
      expect(result.removedCount).toBe(1);
      expect(warnings).toEqual(["Native startpos faction removal failed, using TypeScript: boom"]);
      const reference = await removeFactionsFromStartpos(mini.inner, [mini.freeKeys[1]], { keepRegionOwners: true });
      expect(fs.readFileSync(output).equals(reference.buffer)).toBe(true);
    });

    it("rejects with the TypeScript error when both paths fail", async () => {
      const input = nodePath.join(dir, "both-in.esf");
      fs.writeFileSync(input, mini.inner);
      await expect(
        removeStartposFactions(request(input, nodePath.join(dir, "both-out.esf"), ["nope"]), {
          mode: "on",
          binding,
          warn: () => {},
        }),
      ).rejects.toThrow("None of the requested factions are present.");
    });
  });

  describe("round trip", () => {
    it("rebuilds the unchanged tree and repacks byte-identically to TypeScript", async () => {
      const outer = await wrapCompressed(mini.inner);
      const input = nodePath.join(dir, "rt-in.esf");
      fs.writeFileSync(input, outer);
      const result = await binding!.roundTripEsfFile(input, nodePath.join(dir, "rt.inner"), nodePath.join(dir, "rt.outer"));
      expect(result.wasCompressed).toBe(true);
      expect(fs.readFileSync(nodePath.join(dir, "rt.inner")).equals(mini.inner)).toBe(true);
      const { repackAndVerify } = await import("../tools/esf/src/esf/recompress");
      const typescript = await repackAndVerify(outer, mini.inner);
      expect(fs.readFileSync(nodePath.join(dir, "rt.outer")).equals(typescript.buffer)).toBe(true);
    });
  });
});
