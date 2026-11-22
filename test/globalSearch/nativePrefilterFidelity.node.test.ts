import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vitest";

import { scanBytesForMatches } from "../../src/globalSearch/byteScan";
import { createSearchMatcher } from "../../src/globalSearch/matcher";
import { canPrefilterQuery } from "../../src/globalSearch/nativePrefilter";
import { scanTextForMatches } from "../../src/globalSearch/textScan";
import { getNativeBinding } from "../../src/native/loader";
import { readPackIndex, readPayload } from "../../src/packCore/packFile";
import { decodePackedTextBuffer, isTextPackedFilePath } from "../../src/utility/packFileViewing";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const dataDir = env.WHMM_GAME_DATA ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
const enabled = env.WHMM_FIDELITY === "1" && fs.existsSync(dataDir) && !!getNativeBinding();

// Chosen by inspecting entry counts: script and data packs are text rich, anim2 has ~5000 small
// text files, models4 has ~2700 rigid models (200 MiB).
const DEFAULT_PACKS = "data_script.pack,data.pack,anim2.pack,models4.pack";
const QUERIES = ["faction", "wh3_main", "SetCampaignAI", "xml", "ſ", "\u212A", "中文", "zzqqxx_absent_query"];
const MAX_FILE_BYTES = 32 * 1024 * 1024;
const isRigid = (lower: string) => lower.endsWith(".rigid_model_v2");

// Opt-in: WHMM_FIDELITY=1. Reads game packs read-only and never writes anything.
describe.skipIf(!enabled)("native search pre-filter fidelity on real packs", () => {
  it("never claims a file the TS scanners match", async () => {
    const binding = getNativeBinding()!;
    const packs = (env.WHMM_FIDELITY_PACKS ?? DEFAULT_PACKS)
      .split(",")
      .map((n) => n.trim())
      .filter((n) => n && fs.existsSync(path.join(dataDir, n)));
    const combos = QUERIES.flatMap((query) => [false, true].map((caseSensitive) => ({ query, caseSensitive })));
    for (const name of packs) {
      const packPath = path.join(dataDir, name);
      const pack = readPackIndex(packPath, { game: "wh3" });
      const wanted = pack.entries.filter((e) => {
        const lower = e.name.replace(/\//g, "\\").toLowerCase();
        return isTextPackedFilePath(lower) || isRigid(lower);
      });
      const nativeStart = Date.now();
      const claims = await Promise.all(
        combos.map(async (combo) => {
          const result = await binding.prefilterSearchPack(packPath, {
            game: "wh3",
            ...combo,
            text: true,
            rigid: true,
            maxFileBytes: MAX_FILE_BYTES,
          });
          return { ...combo, noMatch: new Set(result.noMatch), evaluated: result.evaluated, uncertain: result.uncertain };
        }),
      );
      const nativeMs = Date.now() - nativeStart;
      const matchers = combos.map((c) => createSearchMatcher(c.query, { caseSensitive: c.caseSensitive }));
      const names = new Map<string, number>();
      for (const e of wanted) names.set(e.name, (names.get(e.name) ?? 0) + 1);
      const falseNegatives: string[] = [];
      let scanned = 0;
      const tsStart = Date.now();
      for (const entry of wanted) {
        if (entry.file_size > MAX_FILE_BYTES) continue;
        const claimedBySome = claims.some((c) => c.noMatch.has(entry.name));
        if (!claimedBySome) continue; // nothing to verify; TS would scan it anyway
        let buffer: Buffer;
        try {
          buffer = await readPayload(pack, entry, { game: "wh3" });
        } catch {
          continue;
        }
        scanned++;
        const lower = entry.name.replace(/\//g, "\\").toLowerCase();
        const decoded = isRigid(lower) ? undefined : decodePackedTextBuffer(buffer);
        claims.forEach((claim, i) => {
          if (!claim.noMatch.has(entry.name)) return;
          const count = decoded === undefined
            ? scanBytesForMatches(buffer, matchers[i]).length
            : scanTextForMatches(decoded, matchers[i]).length;
          if (count > 0) falseNegatives.push(`${name}:${entry.name} ${JSON.stringify(claim.query)} cs=${claim.caseSensitive}`);
        });
      }
      const tsMs = Date.now() - tsStart;
      const summary = claims
        .filter((c) => canPrefilterQuery({ query: c.query, regex: false }, createSearchMatcher(c.query)))
        .map((c) => `${c.query}/${c.caseSensitive ? "cs" : "ci"}=${c.noMatch.size}`)
        .join(" ");
      console.info(
        `[prefilter fidelity] ${name}: wanted=${wanted.length} duplicatesNames=${[...names.values()].filter((n) => n > 1).length} ` +
          `uncertain(max)=${Math.max(...claims.map((c) => c.uncertain))} claimedFilesVerified=${scanned} ` +
          `nativeMs=${nativeMs} verifyMs=${tsMs} noMatch: ${summary}`,
      );
      expect(falseNegatives.slice(0, 20), `${name} false negatives`).toEqual([]);
    }
  }, 60 * 60 * 1000);
});
