// Opt-in profiling harness for the campaign save read/write workers. Skipped unless WHMM_PROFILE=1.
// Read-only against the user's saves; edited saves go to a temp dir and are deleted afterwards.
//
//   WHMM_PROFILE=1 WHMM_PROFILE_OUT=<dir> [WHMM_PROFILE_SAVES=<;-separated .save paths>] vitest run <this file>
//
// Each measurement runs in a child node process (bundled with esbuild) so maxRSS is real for that run alone.
import { spawnSync } from "child_process";
import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import { describe, it } from "vitest";

const env = process.env;
const enabled = env.WHMM_PROFILE === "1";
const repoRoot = path.resolve(__dirname, "../..");
const outDir = env.WHMM_PROFILE_OUT ?? path.join(os.tmpdir(), "whmm-profile-esf");
const saveDir = path.join(env.APPDATA ?? "", "The Creative Assembly", "Warhammer3", "save_games");

const CHILD_SOURCE = String.raw`
import * as fs from "fs";
import * as path from "path";
import { fork } from "child_process";
import { Session } from "node:inspector";
import { openEsfBuffer, parseEsfDocument, extractCampaignState, applyCampaignEdits, applyCampaignEditsToEsf, repackAndVerify } from "./tools/esf/src/index";

const [mode, file, outDir, profileName, tmpOut] = process.argv.slice(2);
const now = () => performance.now();
const mb = (n) => Math.round((n / 1048576) * 10) / 10;

if (mode === "regions") {
  const o = openEsfBuffer(fs.readFileSync(file)); const st = extractCampaignState(o.buffer, parseEsfDocument(o.buffer));
  console.log("RESULT " + JSON.stringify({ regions: st.regions.map((r) => r.region + "=" + r.faction) }));
} else if (mode === "echo") {
  process.once("message", (len) => { process.send("x".repeat(len), () => process.exit(0)); });
} else main();

function startProfile() {
  const session = new Session(); session.connect();
  session.post("Profiler.enable"); session.post("Profiler.setSamplingInterval", { interval: 500 }); session.post("Profiler.start");
  return session;
}
function stopProfile(session, name) {
  let profile;
  session.post("Profiler.stop", (err, res) => { profile = res.profile; });
  fs.writeFileSync(path.join(outDir, name + ".cpuprofile"), JSON.stringify(profile));
  const byId = new Map(profile.nodes.map((n) => [n.id, n]));
  const self = new Map();
  profile.samples.forEach((id, i) => {
    const n = byId.get(id); const cf = n.callFrame;
    const key = (cf.functionName || "(anon)") + " " + cf.url.replace(/^.*[\\/]/, "") + ":" + (cf.lineNumber + 1);
    self.set(key, (self.get(key) ?? 0) + (profile.timeDeltas[i] ?? 0));
  });
  const total = [...self.values()].reduce((a, b) => a + b, 0);
  return [...self.entries()].sort((a, b) => b[1] - a[1]).slice(0, 20).map(([k, v]) => ({ fn: k, ms: Math.round(v / 100) / 10, pct: Math.round((v / total) * 1000) / 10 }));
}

async function main() {
  const out = {};
  if (mode === "read") {
    const prof = profileName ? startProfile() : null;
    let t = now(); const raw = fs.readFileSync(file); out.fileReadMs = now() - t; out.compressedMB = mb(raw.length);
    t = now(); const opened = openEsfBuffer(raw); out.openDecompressMs = now() - t; out.uncompressedMB = mb(opened.buffer.length); out.wasCompressed = opened.wasCompressed;
    t = now(); const doc = parseEsfDocument(opened.buffer); out.parseMs = now() - t;
    t = now(); const state = extractCampaignState(opened.buffer, doc); out.extractMs = now() - t;
    t = now(); const text = JSON.stringify({ regions: state.regions, faction_to_chars: state.faction_to_chars }); out.stringifyMs = now() - t;
    out.regions = state.regions.length; out.factions = state.faction_to_chars.length;
    out.chars = state.faction_to_chars.reduce((a, f) => a + f.chars.length, 0);
    out.units = state.faction_to_chars.reduce((a, f) => a + f.chars.reduce((b, c) => b + (c.units?.length ?? 0), 0), 0);
    out.warnings = state.warnings.length; out.campaignKey = state.campaignKey;
    const response = { ok: true, campaignKey: state.campaignKey, text, warnings: state.warnings };
    t = now(); const wire = JSON.stringify(response); out.ipcStringifyMs = now() - t; out.payloadMB = mb(Buffer.byteLength(wire));
    t = now(); JSON.parse(wire); out.ipcParseMs = now() - t;
    if (prof) out.top = stopProfile(prof, profileName);
    out.totalWorkerMs = out.fileReadMs + out.openDecompressMs + out.parseMs + out.extractMs + out.stringifyMs;
    // Real fork-channel transfer of a string of the same size.
    const len = text.length;
    t = now();
    await new Promise((resolve) => { const c = fork(process.argv[1], ["echo"]); c.once("message", () => { out.ipcRoundTripMs = now() - t; resolve(); }); c.send(len); });
  } else {
    const raw = fs.readFileSync(file);
    const opened = openEsfBuffer(raw);
    const state = extractCampaignState(opened.buffer, parseEsfDocument(opened.buffer));
    // Realistic edits: one region owner change, one character move, one unit health/xp change, one building change.
    const owners = [...new Set(state.regions.map((r) => r.faction).filter(Boolean))];
    const edits = { actions: [], ownership: {} };
    const ch = state.faction_to_chars.find((f) => f.chars.some((c) => c.units?.length && c.x !== 65535));
    const c = ch.chars.find((c) => c.units?.length && c.x !== 65535); const u = c.units[0];
    edits.actions.push({ type: "update_character", faction: ch.faction, characterId: c.id, changes: { x: { before: c.x, after: c.x + 3 }, y: { before: c.y, after: c.y + 3 } } });
    edits.actions.push({ type: "update_unit", faction: ch.faction, characterId: c.id, unitId: u.id, changes: { health: { before: u.health, after: 50 } } });
    // Owner change: try same-owner-list candidates until one is applied (setup, untimed).
    const target = process["env"]["WHMM_OWNER_REGION"]; const newOwner = process["env"]["WHMM_NEW_OWNER"];
    if (target && newOwner) edits.ownership[target] = newOwner;
    const all = process["env"]["WHMM_OWNER_ALL"];
    if (all) for (const r of state.regions) if (r.faction && r.faction !== all) edits.ownership[r.region] = all;
    out.edits = JSON.stringify(edits.ownership).slice(0, 300);
    if (mode === "write") {
      const prof = profileName ? startProfile() : null;
      const t = now();
      const result = await applyCampaignEdits(fs.readFileSync(file), edits);
      const tw = now(); fs.writeFileSync(tmpOut, result.buffer); out.writeFileMs = now() - tw;
      out.totalMs = now() - t; out.applied = result.applied; out.skipped = result.skipped; out.outMB = mb(result.buffer.length);
      if (prof) out.top = stopProfile(prof, profileName);
    } else {
      let t = now(); const o = openEsfBuffer(raw); out.openMs = now() - t;
      t = now(); const r = applyCampaignEditsToEsf(o.buffer, edits); out.applyMs = now() - t; out.applied = r.applied; out.skipped = r.skipped;
      t = now(); await repackAndVerify(raw, r.buffer); out.repackVerifyMs = now() - t;
    }
  }
  out.maxRSSMB = mb(process.resourceUsage().maxRSS * 1024);
  console.log("RESULT " + JSON.stringify(out));
}
`;

const run = (bundle: string, args: string[], extraEnv: Record<string, string> = {}) => {
  const res = spawnSync(process.execPath, ["--max-old-space-size=4096", bundle, ...args], {
    encoding: "utf8",
    maxBuffer: 1 << 28,
    env: { ...env, NODE_PATH: path.join(repoRoot, "node_modules"), ...extraEnv },
  });
  const line = (res.stdout ?? "").split("\n").find((l) => l.startsWith("RESULT "));
  if (!line) throw new Error(`child failed (${res.status}): ${res.stderr?.slice(0, 2000)} ${res.stdout?.slice(0, 500)}`);
  return JSON.parse(line.slice(7));
};

describe.skipIf(!enabled)("campaign save profile", () => {
  it("profiles read and write paths", async () => {
    const { build } = await import("esbuild");
    fs.mkdirSync(outDir, { recursive: true });
    const bundle = path.join(os.tmpdir(), "whmm-profile-esf-child.cjs");
    await build({
      stdin: { contents: CHILD_SOURCE, resolveDir: repoRoot, loader: "ts" },
      bundle: true, platform: "node", format: "cjs", outfile: bundle, external: ["@napi-rs/lzma"], logLevel: "error",
    });
    if (env.WHMM_PROFILE_REGIONS) {
      const r = run(bundle, ["regions", env.WHMM_PROFILE_REGIONS, outDir]);
      fs.writeFileSync(path.join(outDir, "regions.json"), JSON.stringify(r.regions));
      return;
    }
    if (env.WHMM_PROFILE_TRY) {
      for (const pair of env.WHMM_PROFILE_TRY.split(";")) {
        if (!pair.includes(":")) continue;
        const [region, owner] = pair.split(":");
        const r = run(bundle, ["write", path.join(saveDir, env.WHMM_PROFILE_TRY_SAVE ?? ""), outDir, "", path.join(os.tmpdir(), "whmm-try.save")], { WHMM_OWNER_REGION: region, WHMM_NEW_OWNER: owner, WHMM_OWNER_ALL: process["env"]["WHMM_PROFILE_ALL"] ?? "" });
        console.log(pair, JSON.stringify({ edits: r.edits, applied: r.applied, skippedN: r.skipped.length, skippedOther: r.skipped.filter((x: string) => !x.includes("holds no region")).slice(0, 5), totalMs: r.totalMs }));
      }
      fs.rmSync(path.join(os.tmpdir(), "whmm-try.save"), { force: true });
      return;
    }
    const all = fs.readdirSync(saveDir).filter((f) => f.endsWith(".save")).map((f) => ({ f, size: fs.statSync(path.join(saveDir, f)).size })).sort((a, b) => b.size - a.size);
    const picks = env.WHMM_PROFILE_SAVES ? env.WHMM_PROFILE_SAVES.split(";") : [all[0].f, "Reikland.12842985917.save", all[all.length - 1].f].map((f) => path.join(saveDir, f));
    const results: unknown[] = [];
    const tmp = path.join(os.tmpdir(), "whmm-profile-esf-out.save");
    picks.forEach((file, i) => {
      const r: Record<string, unknown> = { file: path.basename(file) };
      r.read = run(bundle, ["read", file, outDir]);
      if (i === 0) {
        r.readProfiled = run(bundle, ["read", file, outDir, "read-largest"]);
        const wEnv = { WHMM_OWNER_REGION: env.WHMM_OWNER_REGION ?? "wh3_main_combi_region_stormvrack_mount", WHMM_NEW_OWNER: env.WHMM_NEW_OWNER ?? "wh3_dlc25_dwf_malakai" };
        r.writeSteps = run(bundle, ["writeSteps", file, outDir, "", tmp], wEnv);
        r.write = run(bundle, ["write", file, outDir, "", tmp], wEnv);
        r.writeProfiled = run(bundle, ["write", file, outDir, "write-largest", tmp], wEnv);
        fs.rmSync(tmp, { force: true });
      }
      results.push(r);
      console.log(JSON.stringify(r));
    });
    fs.writeFileSync(path.join(outDir, "campaignSaveProfile.json"), JSON.stringify(results, null, 1));
  }, 3_600_000);
});
