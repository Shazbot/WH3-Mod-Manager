// S22-0 real-data oracle (opt-in: WHMM_S22_REAL=1). Reads the installed Mixer pack, vanilla db.pack and a real save from
// COPIES in %TEMP%\whmm-s22-0-real-* (the originals are only stat-ed or copied) and checks the numbers recorded in
// real-oracle.json (outside the repo, WHMM_S22_ORACLE): the Mixer removal set, the cache key hash, the trimmed
// startpos sha256 and the save read text sha256. WHMM_S22_ORACLE_WRITE=1 records them instead of comparing.
// The trim runs the napi call in-process (about 17 s, 1 GB); S22-1/S22-3 point the same checks at the Rust commands.
import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

import { readCampaignSaveState } from "../../src/esfMap/campaignSaveNative";
import { readPackIndex, readPayload } from "../../src/packCore/packFile";
import { parseDbTable, readDbTablePreamble } from "../../src/packCore/dbCodec";
import { resolveKeyValue } from "../../src/packFileSerializer";
import { DBNameToDBVersions, initializeAllSchemaForGame } from "../../src/schema";
import { legacyCacheKey, legacyNativeWorker } from "../helpers/legacyEsf/mixerStartpos";

const env = process.env;
const ENABLED = env.WHMM_S22_REAL === "1";
const WRITE = env.WHMM_S22_ORACLE_WRITE === "1";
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
const STARTPOS = "campaigns\\wh3_main_combi\\startpos.esf";
const sha256 = (bytes: Buffer | string) => createHash("sha256").update(bytes).digest("hex");

let dir: string;
beforeAll(() => {
  if (ENABLED) dir = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-s22-0-real-"));
});
afterAll(() => {
  if (dir) fs.rmSync(dir, { recursive: true, force: true });
});

const factionKeys = async (packPath: string): Promise<string[]> => {
  const pack = readPackIndex(packPath, { game: "wh3" });
  const keys: string[] = [];
  const versions = DBNameToDBVersions.wh3.factions_tables;
  for (const entry of pack.entries.filter((e) => e.name.toLowerCase().startsWith("db\\factions_tables\\"))) {
    const payload = await readPayload(pack, entry);
    const preamble = readDbTablePreamble(payload);
    const schema = versions.find((v) => v.version === preamble.version) ?? versions[0];
    const table = parseDbTable(payload, schema);
    const keyIndex = schema.fields.findIndex((f) => f.name === "key");
    for (const row of table.rows) {
      const value = resolveKeyValue(schema.fields[keyIndex].field_type, row.cells[keyIndex].fields);
      if (value) keys.push(value);
    }
  }
  return keys;
};
describe.skipIf(!ENABLED)("S22 real-data oracle (copies in %TEMP%)", () => {
  it("Mixer removal set, cache key, trimmed startpos and save read match the oracle", async () => {
    await initializeAllSchemaForGame("wh3");
    const origStat = fs.lstatSync(MIXER);
    const mixerCopy = path.join(dir, "!b_mixer.pack");
    const dbCopy = path.join(dir, "db.pack");
    const saveCopy = path.join(dir, path.basename(SAVE));
    fs.copyFileSync(MIXER, mixerCopy);
    fs.copyFileSync(DB_PACK, dbCopy);
    fs.copyFileSync(SAVE, saveCopy);
    const saveStat = fs.lstatSync(SAVE);

    const mixerKeys = new Set(await factionKeys(mixerCopy));
    const vanillaKeys = new Set(await factionKeys(dbCopy));
    const removal = [...mixerKeys].filter((key) => !vanillaKeys.has(key)).sort();
    const key = legacyCacheKey({
      path: MIXER,
      size: fs.statSync(mixerCopy).size,
      lastChangedLocal: origStat.mtimeMs,
      mtimeMs: origStat.mtimeMs,
      keys: removal,
    });

    const pack = readPackIndex(mixerCopy, { game: "wh3" });
    const entry = pack.entries.find((e) => e.name.replaceAll("/", "\\").toLowerCase() === STARTPOS)!;
    const input = path.join(dir, "startpos.input");
    const output = path.join(dir, "startpos.trimmed.esf");
    fs.writeFileSync(input, await readPayload(pack, entry));
    const report = await legacyNativeWorker({ inputPath: input, outputPath: output, keys: removal });
    const trimmed = fs.readFileSync(output);

    const read = await readCampaignSaveState(saveCopy, undefined);

    const tsCache = fs.existsSync(path.join(TS_CACHE_DIR, `${key.sha256}.esf`))
      ? sha256(fs.readFileSync(path.join(TS_CACHE_DIR, `${key.sha256}.esf`)))
      : null;
    const actual = {
      mixer: { path: MIXER, size: origStat.size, mtimeMs: origStat.mtimeMs, packSha256: sha256(fs.readFileSync(mixerCopy)) },
      removalKeyCount: removal.length,
      removalKeys: removal,
      removalKeysSha256: sha256(JSON.stringify(removal)),
      cacheKeyJsonSha256: sha256(key.json),
      cacheKeyJsonLength: key.json.length,
      cacheKeyHash: key.sha256,
      cacheFileName: `${key.sha256}.esf`,
      trimmed: { sha256: sha256(trimmed), size: trimmed.length, removedCount: report.removedCount, keptRegionOwners: report.keptRegionOwners.length },
      existingTsCacheFileSha256: tsCache,
      save: {
        name: path.basename(SAVE),
        size: saveStat.size,
        mtimeMs: saveStat.mtimeMs,
        fileSha256: sha256(fs.readFileSync(saveCopy)),
        readTextSha256: sha256(Buffer.from(read.text, "utf8")),
        readTextLength: read.text.length,
        campaignKey: read.campaignKey,
        warnings: read.warnings.length,
      },
    };
    if (WRITE) {
      fs.writeFileSync(ORACLE_PATH, JSON.stringify({ recordedAt: new Date().toISOString(), headAtRecording: "d45b13fa", ...actual }, null, 2) + "\n");
      return;
    }
    const oracle = JSON.parse(fs.readFileSync(ORACLE_PATH, "utf8"));
    const { recordedAt: _a, headAtRecording: _b, ...expected } = oracle;
    expect(actual).toEqual(expected);
  }, 180_000);
});
