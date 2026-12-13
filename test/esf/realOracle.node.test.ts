// S22 real-data oracle (opt-in: WHMM_S22_REAL=1) through the Rust commands, on COPIES in %TEMP%\whmm-s22-1-real-* (the
// installed packs and the real save are only copied). The numbers (Mixer removal set, cache key hash, trimmed startpos
// sha256, save read text sha256) were recorded by S22-0 from the TypeScript path in real-oracle.json (outside the repo,
// WHMM_S22_ORACLE); S22-2 removed that path, so the file is only read now.
import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { describe, expect, it } from "vitest";

import { getNativeBinding } from "../../src/native/loader";
import { legacyCacheKey } from "../helpers/legacyEsf/mixerStartpos";
import { runCommand, rustMixerTrim } from "../helpers/rustEsf";

const env = process.env;
const ENABLED = env.WHMM_S22_REAL === "1";
const ORACLE_PATH = env.WHMM_S22_ORACLE ?? "K:\\wh3mods\\rust-port-handoff-4-files\\s22\\real-oracle.json";
const GAME_DIR = env.WHMM_GAME_DIR ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III";
const APPDATA = env.APPDATA ?? "";
const MIXER = path.join(GAME_DIR, "data", "!b_mixer.pack");
const DB_PACK = path.join(GAME_DIR, "data", "db.pack");
const SAVE = path.join(
  APPDATA,
  "The Creative Assembly",
  "Warhammer3",
  "save_games",
  "Reikland_Auto-save.12842985917.save",
);
const TS_CACHE_DIR = path.join(APPDATA, "wh3mm", "mixer-startpos");
const sha256 = (bytes: Buffer | string) => createHash("sha256").update(bytes).digest("hex");

// S22-1: the same oracle through the Rust commands, on copies in %TEMP%\\whmm-s22-1-real-* (the installed packs and the
// real save are only copied). The cache file name depends on the path of the Mixer pack, so the trim on a copy is named
// after the copy's path (checked against the frozen TypeScript key function); the name `b0fb9c00...` of the installed
// path is pinned by the Rust test `real_oracle_cache_key` (WHMM_S22_REAL=1) over the recorded removal keys. A copy of the
// file the TypeScript wrote, seeded under the copy's key, must be a `cached` hit and stay untouched.
describe.skipIf(!ENABLED || !getNativeBinding())("S22 real-data oracle through the Rust commands (copies in %TEMP%)", () => {
  it("trim, cached hit on a seeded TypeScript-written file, and save read equal the oracle", async () => {
    const oracle = JSON.parse(fs.readFileSync(ORACLE_PATH, "utf8"));
    const work = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-s22-1-real-"));
    try {
      const origStat = fs.lstatSync(MIXER);
      const mixerCopy = path.join(work, "!b_mixer.pack");
      const dbCopy = path.join(work, "db.pack");
      const saveCopy = path.join(work, path.basename(SAVE));
      fs.copyFileSync(MIXER, mixerCopy);
      fs.copyFileSync(DB_PACK, dbCopy);
      fs.copyFileSync(SAVE, saveCopy);
      const world = (userData: string) => ({
        userData,
        sortedMods: [{ name: "!b_mixer.pack", path: mixerCopy, lastChangedLocal: origStat.mtimeMs }],
        vanillaMods: [{ path: dbCopy }],
      });
      const keyHash = legacyCacheKey({
        path: mixerCopy,
        size: fs.statSync(mixerCopy).size,
        lastChangedLocal: origStat.mtimeMs,
        mtimeMs: origStat.mtimeMs,
        keys: oracle.removalKeys,
      }).sha256;

      const events: string[] = [];
      const built = await rustMixerTrim(world(path.join(work, "u1")), (e) => events.push(e));
      expect(events).toEqual([
        "log:Mixer startpos: 254 Mixer factions, 254 unused",
        "toast:info:Removing 254 unused Mixer factions (first time takes ~15 s)",
        "log:Mixer startpos: removed 242 factions, kept 5 region owners",
      ]);
      expect(sha256(built!)).toBe(oracle.trimmed.sha256);
      expect(built!.length).toBe(oracle.trimmed.size);
      expect(fs.readdirSync(path.join(work, "u1", "mixer-startpos"))).toEqual([`${keyHash}.esf`]);

      const warm: string[] = [];
      expect(sha256((await rustMixerTrim(world(path.join(work, "u1")), (e) => warm.push(e)))!)).toBe(oracle.trimmed.sha256);
      expect(warm).toEqual(["log:Mixer startpos: 254 Mixer factions, 254 unused"]);

      // a copy of the file the TypeScript wrote, under the key of this world: a hit, byte for byte untouched
      const tsFile = path.join(TS_CACHE_DIR, oracle.cacheFileName);
      if (fs.existsSync(tsFile)) {
        const seeded = path.join(work, "u2", "mixer-startpos");
        fs.mkdirSync(seeded, { recursive: true });
        fs.copyFileSync(tsFile, path.join(seeded, `${keyHash}.esf`));
        const hit: string[] = [];
        const cached = await rustMixerTrim(world(path.join(work, "u2")), (e) => hit.push(e));
        expect(hit).toEqual(["log:Mixer startpos: 254 Mixer factions, 254 unused"]);
        expect(sha256(cached!)).toBe(oracle.trimmed.sha256);
      }

      const read = await runCommand<{ campaignKey: string | null; text: string; warnings: string[] }>("campaign_save_read", {
        filePath: saveCopy,
      });
      expect(sha256(Buffer.from(read.text, "utf8"))).toBe(oracle.save.readTextSha256);
      expect(read.text.length).toBe(oracle.save.readTextLength);
      expect(read.campaignKey).toBe(oracle.save.campaignKey);
      expect(read.warnings.length).toBe(oracle.save.warnings);
    } finally {
      fs.rmSync(work, { recursive: true, force: true });
    }
  }, 240_000);
});
