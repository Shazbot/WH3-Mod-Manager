import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import { campaignEditsToJson } from "../src/esfMap/campaignSaveNative";
import { getNativeBinding, getNativeCandidates } from "../src/native/loader";

// Opt-in: WHMM_FIDELITY=1. Native-only (the TypeScript implementation is gone): every run must succeed, and the Rust port
// verifies its own output before it writes it. Reads the user's saves (read-only); edited copies and outputs go to a temp directory on the
// system drive and are deleted afterwards.
//
//   WHMM_FIDELITY=1 [WHMM_FIDELITY_SAVES=<;-separated .save paths | "all">] vitest run <this file>
//
// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const saveDir = path.join(env.APPDATA ?? "", "The Creative Assembly", "Warhammer3", "save_games");
const binding = getNativeBinding();
const enabled = env.WHMM_FIDELITY === "1" && !!binding && fs.existsSync(saveDir);
const repoRoot = path.resolve(__dirname, "..");

const MB = (kb: number) => `${(kb / 1024).toFixed(0)} MB`;
const SEC = (ms: number) => `${(ms / 1000).toFixed(1)} s`;

const CHILD = String.raw`
const fs = require("fs");
const [mode, nodeFile, input, output, extra, resultFile] = process.argv.slice(2);
(async () => {
  const started = process.hrtime.bigint();
  const out = {};
  if (mode === "read") {
    const resources = extra && fs.existsSync(extra) ? fs.readFileSync(extra, "utf8") : null;
    fs.writeFileSync(output, await require(nodeFile).readCampaignStateFile(input, resources));
  } else {
    out.result = JSON.parse(await require(nodeFile).applyCampaignEditsFile(input, output, fs.readFileSync(extra, "utf8")));
  }
  out.ms = Number(process.hrtime.bigint() - started) / 1e6;
  out.maxRssKb = process.resourceUsage().maxRSS;
  out.heapUsedMb = process.memoryUsage().heapUsed / 1048576;
  fs.writeFileSync(resultFile, JSON.stringify(out));
})().catch((error) => { fs.writeFileSync(resultFile, JSON.stringify({ error: error.message })); process.exit(1); });
`;

interface ChildResult {
  ms: number;
  maxRssKb: number;
  heapUsedMb: number;
  result?: { applied: string[]; skipped: string[] };
  error?: string;
}

interface State {
  campaignKey: string | null;
  regions: {
    faction: string | null;
    region: string;
    buildings: { building: string; type: string; template: string }[] | null;
  }[];
  faction_to_chars: {
    faction: string;
    chars: { id: number; x: number; y: number; units?: { id: number; xp: number; health: number }[] }[];
    diplo: Record<string, string[]>;
  }[];
  warnings: string[];
}

const pickSaves = (): string[] => {
  const all = fs
    .readdirSync(saveDir)
    .filter((f) => f.endsWith(".save"))
    .map((f) => ({ f, size: fs.statSync(path.join(saveDir, f)).size }))
    .sort((a, b) => b.size - a.size);
  const configured = env.WHMM_FIDELITY_SAVES?.trim();
  if (configured === "all") return all.map((s) => path.join(saveDir, s.f));
  if (configured) return configured.split(";").filter(Boolean);
  return [all[0].f, "Reikland.12842985917.save", "The Western Provinces.12146755628.save"]
    .filter((f) => fs.existsSync(path.join(saveDir, f)))
    .map((f) => path.join(saveDir, f));
};

describe.skipIf(!enabled)("native campaign save on the user's saves", () => {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-campaign-fidelity-"));
  afterAll(() => fs.rmSync(work, { recursive: true, force: true }));
  const nodeFile = enabled ? (getNativeCandidates().find((candidate) => fs.existsSync(candidate)) as string) : "";
  const childFile = path.join(work, "child.cjs");
  const summary: string[] = [];
  fs.writeFileSync(childFile, CHILD);

  let runCounter = 0;
  const runChild = (mode: "read" | "write", input: string, extra: string) => {
    const id = runCounter++;
    const output = path.join(work, `out-${id}.native`);
    const resultFile = path.join(work, `out-${id}.native.json`);
    const child = spawnSync(process.execPath, [childFile, mode, nodeFile, input, output, extra, resultFile], {
      env: { ...env },
      encoding: "utf8",
      timeout: 1_800_000,
      maxBuffer: 1 << 26,
    });
    const result = (
      fs.existsSync(resultFile) ? JSON.parse(fs.readFileSync(resultFile, "utf8")) : { error: child.stderr }
    ) as ChildResult;
    expect(result.error, `${mode} ${path.basename(input)}`).toBeUndefined();
    return { result, output };
  };

  const saves = enabled ? pickSaves() : [];

  it("extracts the state of every selected save", { timeout: 14_400_000 }, () => {
    let passed = 0;
    for (const save of saves) {
      // Resource keys for a share of the templates the save uses, so the resource_key path runs too.
      const bare = runChild("read", save, "");
      const templates = new Set<string>();
      for (const region of (JSON.parse(fs.readFileSync(bare.output, "utf8")) as State).regions)
        for (const slot of region.buildings ?? []) templates.add(slot.template.toLowerCase());
      const resources: Record<string, string> = {};
      [...templates].forEach((template, index) => {
        if (index % 3 !== 2) resources[template] = `res_${template}`;
      });
      const resourcesFile = path.join(work, "resources.json");
      fs.writeFileSync(resourcesFile, JSON.stringify(resources));
      fs.rmSync(bare.output, { force: true });

      const native = runChild("read", save, resourcesFile);
      const state = JSON.parse(fs.readFileSync(native.output, "utf8")) as State;
      expect(state.regions.length, path.basename(save)).toBeGreaterThan(0);
      expect(state.faction_to_chars.length, path.basename(save)).toBeGreaterThan(0);
      if (templates.size)
        expect(state.regions.some((r) => r.buildings?.some((b) => (b as { resource_key?: string }).resource_key))).toBe(
          true,
        );
      passed += 1;
      const row = `read ${path.basename(save)}: ${state.regions.length} regions, ${state.faction_to_chars.length} factions | native ${SEC(native.result.ms)}, peak RSS ${MB(native.result.maxRssKb)}, JS heap ${native.result.heapUsedMb.toFixed(1)} MB`;
      summary.push(row);
      console.log(row);
      fs.rmSync(native.output, { force: true });
    }
    console.log(`read fidelity: ${passed}/${saves.length} saves extracted`);
    expect(passed).toBe(saves.length);
  });

  const writeFidelity = async (source: string, only?: string[], requireTransfer = true) => {
    const copy = path.join(work, `copy-${runCounter}.save`);
    fs.copyFileSync(source, copy);
    console.log(`write fidelity on a copy of ${path.basename(source)}`);

    // Targets come from the native extraction.
    const stateRun = runChild("read", copy, "");
    const state = JSON.parse(fs.readFileSync(stateRun.output, "utf8")) as State;
    fs.rmSync(stateRun.output, { force: true });
    const onMap = (c: { x: number }) => c.x !== 65535;
    const withUnits = state.faction_to_chars.flatMap((f) =>
      f.chars.filter((c) => c.units?.length && onMap(c)).map((c) => ({ faction: f.faction, c })),
    );
    expect(withUnits.length).toBeGreaterThan(5);

    const nativeTry = async (edits: unknown) => {
      const output = path.join(work, "trial.save");
      const result = JSON.parse(
        await binding!.applyCampaignEditsFile(copy, output, campaignEditsToJson(edits as never)),
      ) as {
        applied: string[];
        skipped: string[];
      };
      fs.rmSync(output, { force: true });
      return result;
    };

    // 1. The profiler's edit set: a move, a health change and one region transfer.
    const lead = withUnits[0];
    const moveAction = (entry: { faction: string; c: { id: number; x: number; y: number } }, dx = 3, dy = 3) => ({
      type: "update_character",
      faction: entry.faction,
      characterId: entry.c.id,
      changes: { x: { before: entry.c.x, after: entry.c.x + dx }, y: { before: entry.c.y, after: entry.c.y + dy } },
    });
    const healthAction = (entry: (typeof withUnits)[number], after: number) => ({
      type: "update_unit",
      faction: entry.faction,
      characterId: entry.c.id,
      unitId: entry.c.units![0].id,
      changes: { health: { before: entry.c.units![0].health, after } },
    });
    // A transfer the save accepts: the profiler's default first, then a search over regions and owners.
    // Provinces group neighbouring regions, so the owners of nearby regions in the list are the likeliest valid targets.
    const candidates: [string, string][] = [
      [
        env.WHMM_OWNER_REGION ?? "wh3_main_combi_region_stormvrack_mount",
        env.WHMM_NEW_OWNER ?? "wh3_dlc25_dwf_malakai",
      ],
    ];
    state.regions.forEach((region, index) => {
      if (!region.faction) return;
      const near = new Set<string>();
      for (let d = 1; d <= 6; d++)
        for (const other of [state.regions[index - d], state.regions[index + d]])
          if (other?.faction && other.faction !== region.faction) near.add(other.faction);
      for (const owner of near) candidates.push([region.region, owner]);
    });
    const transfers: Record<string, string> = {};
    let trials = 0;
    for (const [region, owner] of candidates) {
      if (Object.keys(transfers).length >= 3 || trials >= 60) break;
      if (Object.keys(transfers).includes(region)) continue;
      trials += 1;
      const trial = await nativeTry({ ownership: { [region]: owner }, actions: [] });
      if (trial.applied.length === 1 && !trial.applied[0].includes("already owned") && !trial.skipped.length)
        transfers[region] = owner;
    }
    console.log(`transfer search: ${trials} trials, accepted ${JSON.stringify(transfers)}`);
    if (requireTransfer) expect(Object.keys(transfers).length, "a region transfer the save accepts").toBeGreaterThan(0);
    const firstTransfer = Object.entries(transfers).slice(0, 1);

    const scenarios: { label: string; edits: unknown }[] = [];
    scenarios.push({
      label: "profiler",
      edits: { ownership: Object.fromEntries(firstTransfer), actions: [moveAction(lead), healthAction(lead, 50)] },
    });

    // 2. Diplomacy, buildings, ranks and many moves.
    const actions: unknown[] = [];
    const chars = state.faction_to_chars;
    const pairs: [string, string][] = [];
    for (let i = 0; i + 1 < chars.length && pairs.length < 4; i += 2)
      pairs.push([chars[i].faction, chars[i + 1].faction]);
    const relationOf = (a: string, b: string) => {
      const group = chars.find((f) => f.faction === a)!;
      return ["mil_ally", "non_aggression", "trade", "war", "vassals", "mil_access", "def_ally"].filter((field) =>
        group.diplo[field].includes(b),
      );
    };
    pairs.forEach(([a, b], index) => {
      const before = relationOf(a, b);
      const after =
        index === 0
          ? ["war"]
          : index === 1
            ? ["trade", "non_aggression"]
            : index === 2
              ? ["vassals"]
              : before.includes("war")
                ? []
                : ["mil_ally", "mil_access"];
      actions.push({ type: "set_diplomacy", faction: a, targetFaction: b, before, after });
    });
    actions.push({ type: "make_peace", faction: chars[0].faction, targetFaction: chars[1].faction });
    let buildingActions = 0;
    for (const region of state.regions) {
      if (buildingActions >= 6 || !region.buildings) continue;
      region.buildings.forEach((slot, slotIndex) => {
        if (buildingActions >= 6 || slot.type === "primary" || !slot.building) return;
        const next = slot.building.replace(
          /(\d+)((?:_[a-z]+)?)$/,
          (_m, n: string, tail: string) => `${Number(n) + 1}${tail}`,
        );
        if (next === slot.building) return;
        actions.push({
          type: "set_building",
          region: region.region,
          slotIndex,
          before: slot,
          after: { ...slot, building: next },
        });
        buildingActions += 1;
      });
    }
    let rankActions = 0;
    for (const entry of withUnits) {
      for (const unit of entry.c.units!) {
        if (rankActions >= 8 || unit.xp >= 9) continue;
        actions.push({
          type: "update_unit",
          faction: entry.faction,
          characterId: entry.c.id,
          unitId: unit.id,
          changes: { xp: { before: unit.xp, after: unit.xp + 1 } },
        });
        rankActions += 1;
        break;
      }
    }
    withUnits.slice(1, 13).forEach((entry, index) => {
      actions.push(moveAction(entry, 2 + index, 5 - index));
      actions.push(healthAction(entry, 10 + index * 7));
    });
    scenarios.push({ label: "mixed", edits: { turn: 77, actions } });

    // 3. Several region transfers with their garrisons, plus a skipped abandonment.
    scenarios.push({
      label: "transfers",
      edits: { ownership: { ...transfers, wh3_main_combi_region_nowhere: null }, actions: [] },
    });

    // 4. Everything together.
    scenarios.push({
      label: "combined",
      edits: {
        turn: 77,
        ownership: transfers,
        actions: [...(actions as unknown[]), moveAction(lead), healthAction(lead, 50)],
      },
    });

    const rows: string[] = [];
    for (const scenario of scenarios.filter((entry) => !only || only.includes(entry.label))) {
      const editsFile = path.join(work, `edits-${scenario.label}.json`);
      fs.writeFileSync(editsFile, campaignEditsToJson(scenario.edits as never));
      const native = runChild("write", copy, editsFile);
      const nativeBytes = fs.statSync(native.output).size;
      const result = native.result.result!;
      expect(result.applied.length + result.skipped.length, `${scenario.label} edits accounted for`).toBeGreaterThan(0);
      // The output is a valid save: the Rust port verified it before writing, and it reads back.
      const reread = runChild("read", native.output, "");
      expect(
        (JSON.parse(fs.readFileSync(reread.output, "utf8")) as State).regions.length,
        `${scenario.label} re-read`,
      ).toBeGreaterThan(0);
      const row = `write ${scenario.label}: ${result.applied.length} applied, ${result.skipped.length} skipped, output ${(nativeBytes / 1048576).toFixed(1)} MB | native ${SEC(native.result.ms)}, peak RSS ${MB(native.result.maxRssKb)}, JS heap ${native.result.heapUsedMb.toFixed(1)} MB`;
      rows.push(row);
      summary.push(row);
      console.log(row);
      if (scenario.label !== "combined") console.log(`  applied sample: ${result.applied.slice(0, 3).join(" | ")}`);
      if (result.skipped.length) console.log(`  skipped sample: ${result.skipped.slice(0, 3).join(" | ")}`);
      fs.rmSync(reread.output, { force: true });
      fs.rmSync(native.output, { force: true });
    }
    expect(rows.length).toBeGreaterThan(0);
    fs.rmSync(copy, { force: true });
    fs.writeFileSync(path.join(os.tmpdir(), "whmm-campaign-fidelity-summary.txt"), summary.join("\n"));
  };

  it("writes edited copies of the largest save", { timeout: 7_200_000 }, async () => {
    await writeFidelity(saves[0]);
  });

  // The other default saves get the heaviest scenario too.
  it.skipIf(saves.length > 3)(
    "writes the combined scenario on the remaining selected saves",
    { timeout: 7_200_000 },
    async () => {
      for (const save of saves.slice(1)) await writeFidelity(save, ["combined"], false);
    },
  );
});
