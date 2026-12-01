import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, describe, expect, it } from "vitest";

import { collectFactionKeys } from "../tools/esf/src/edit/removeFaction";
import { parseCbabStringTables, readCaabHeader } from "../tools/esf/src/esf/codecs/caabBinary";
import { buildCaabTree } from "../tools/esf/src/esf/codecs/caabTree";
import { openEsfBuffer } from "../tools/esf/src/esf/compressed";
import { getNativeBinding, getNativeCandidates } from "../src/native/loader";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const startposPath =
  env.WHMM_STARTPOS ??
  "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data\\campaigns\\wh3_main_combi\\startpos.esf";
const binding = getNativeBinding();
const enabled = env.WHMM_FIDELITY === "1" && fs.existsSync(startposPath) && !!binding;

const MB = (bytes: number) => `${(bytes / 1048576).toFixed(0)} MB`;
const CHILD = `
const fs = require("fs");
const [input, output, keysFile, optionsJson, resultFile, nodeFile] = process.argv.slice(2);
(async () => {
  const keys = JSON.parse(fs.readFileSync(keysFile, "utf8")), options = JSON.parse(optionsJson);
  const started = process.hrtime.bigint();
  const report = await require(nodeFile).removeFactionsFromStartposFile(input, output, keys, options);
  const ms = Number(process.hrtime.bigint() - started) / 1e6;
  fs.writeFileSync(resultFile, JSON.stringify({ ms, maxRssKb: process.resourceUsage().maxRSS, heapUsedMb: process.memoryUsage().heapUsed / 1048576, report }));
})().catch((error) => { fs.writeFileSync(resultFile, JSON.stringify({ error: error.message })); process.exit(1); });
`;

interface ChildResult {
  ms: number;
  maxRssKb: number;
  heapUsedMb: number;
  report: unknown;
  error?: string;
}

// Opt-in: WHMM_FIDELITY=1. Reads the vanilla startpos (read-only); every output goes to a temp directory.
describe.skipIf(!enabled)("native ESF on the vanilla startpos", () => {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-esf-fidelity-"));
  const nodeFile = getNativeCandidates().find((candidate) => fs.existsSync(candidate)) as string;
  const outer = fs.readFileSync(startposPath);
  afterAll(() => fs.rmSync(work, { recursive: true, force: true }));
  const childFile = path.join(work, "child.cjs");
  fs.writeFileSync(childFile, CHILD);

  const runChild = (label: string, keys: string[], options: object) => {
    const keysFile = path.join(work, `${label}.keys.json`);
    const output = path.join(work, `${label}.native.esf`);
    const resultFile = path.join(work, `${label}.native.json`);
    fs.writeFileSync(keysFile, JSON.stringify(keys));
    const child = spawnSync(
      process.execPath,
      [childFile, startposPath, output, keysFile, JSON.stringify(options), resultFile, nodeFile],
      {
        env: { ...env },
        encoding: "utf8",
        timeout: 1_200_000,
      },
    );
    const result = (
      fs.existsSync(resultFile) ? JSON.parse(fs.readFileSync(resultFile, "utf8")) : { error: child.stderr }
    ) as ChildResult;
    return { result, output };
  };

  it("round-trips the unchanged tree and repacks to a file that reads back to it", { timeout: 600_000 }, async () => {
    const inner = path.join(work, "roundtrip.inner");
    const repacked = path.join(work, "roundtrip.outer");
    const started = Date.now();
    const trip = await binding!.roundTripEsfFile(startposPath, inner, repacked);
    const nativeMs = Date.now() - started;
    expect(trip.wasCompressed).toBe(true);

    const source = openEsfBuffer(outer).buffer;
    const nativeInner = fs.readFileSync(inner);
    expect(nativeInner.equals(source)).toBe(true); // the shipped file uses the minimal CAULEB128 form everywhere
    const reopened = openEsfBuffer(fs.readFileSync(repacked));
    expect(reopened.wasCompressed).toBe(true);
    expect(reopened.buffer.equals(source)).toBe(true);
    console.log(
      `round trip: ${trip.recordCount} records, inner ${MB(trip.innerBytes)}, outer ${MB(trip.outerBytes)}; native ${nativeMs} ms`,
    );
  });

  it("removes a Mixer-like key set and verifies its own output", { timeout: 1_800_000 }, async () => {
    const source = openEsfBuffer(outer).buffer;
    const header = readCaabHeader(source);
    const tables = parseCbabStringTables(source, header.recordNamesOffset);
    const keys = collectFactionKeys(buildCaabTree(source, header, tables), source, tables);

    // Like buildRemovalSet: some Mixer factions are still used elsewhere, so prune keys the file proves are used.
    const prune = async (
      candidates: string[],
      options: { keepRegionOwners: boolean; transfers?: Record<string, string> },
    ) => {
      let current = [...candidates];
      for (let attempt = 0; attempt < 60; attempt++) {
        try {
          await binding!.removeFactionsFromStartposFile(startposPath, path.join(work, "probe.esf"), current, options);
          return current;
        } catch (error) {
          const match = /^Unresolved reference to (\S+):/.exec((error as Error).message);
          if (!match) throw error;
          current = current.filter((key) => key !== match[1]);
        }
      }
      throw new Error("could not find a removable key set");
    };

    // Probe with keepRegionOwners: the report lists which keys own regions, without a TypeScript owner scan.
    const usable = await prune(
      keys.filter((_, i) => i % 3 !== 1),
      { keepRegionOwners: true },
    );
    const probe = await binding!.removeFactionsFromStartposFile(startposPath, path.join(work, "probe.esf"), usable, {
      keepRegionOwners: true,
    });
    const held = probe.keptRegionOwners;
    const free = usable.filter((key) => !held.includes(key));
    expect(free.length).toBeGreaterThan(150);

    const scenarios: {
      label: string;
      keys: string[];
      options: { keepRegionOwners: boolean; transfers?: Record<string, string> };
    }[] = [
      {
        label: "keep-owners",
        keys: await prune([...free.filter((_, i) => i % 3 === 0).slice(0, 150), ...held.slice(0, 6)], {
          keepRegionOwners: true,
        }),
        options: { keepRegionOwners: true },
      },
    ];
    const survivor = free.find((key) => !scenarios[0].keys.includes(key))!;
    const transferred = held[10];
    const transferOptions = { keepRegionOwners: false, transfers: { [transferred]: survivor } };
    scenarios.push({
      label: "transfer",
      keys: await prune(
        [transferred, ...free.filter((_, i) => i % 7 === 0).slice(0, 40)].filter((key) => key !== survivor),
        transferOptions,
      ),
      options: transferOptions,
    });

    const rows: string[] = [];
    for (const scenario of scenarios) {
      const native = runChild(scenario.label, scenario.keys, scenario.options);
      expect(native.result.error, `native ${scenario.label}`).toBeUndefined();
      const report = native.result.report as {
        removedKeys: string[];
        keptRegionOwners: string[];
        factionsBefore: number;
        factionsAfter: number;
      };
      expect(report.factionsAfter).toBe(report.factionsBefore - report.removedKeys.length);
      // The output reads back as a valid startpos.
      const written = openEsfBuffer(fs.readFileSync(native.output));
      expect(written.buffer.length).toBeGreaterThan(0);
      rows.push(
        `${scenario.label}: ${scenario.keys.length} requested, ${report.removedKeys.length} removed, ${report.keptRegionOwners.length} kept, ` +
          `${report.factionsBefore} -> ${report.factionsAfter} factions | native ${(native.result.ms / 1000).toFixed(1)} s, peak RSS ${(native.result.maxRssKb / 1024).toFixed(0)} MB, JS heap ${native.result.heapUsedMb.toFixed(1)} MB`,
      );
    }
    console.log(rows.join("\n"));
  });
});
