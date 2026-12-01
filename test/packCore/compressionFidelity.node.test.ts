import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vitest";
import { decompressPackedPayload } from "../../src/packCore/compression";
import { readPackIndex, readRawPayload } from "../../src/packCore/packFile";
import { getNativeBinding } from "../../src/native/loader";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const dataDir = env.WHMM_GAME_DATA ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
const enabled = env.WHMM_FIDELITY === "1" && fs.existsSync(dataDir) && !!getNativeBinding();
const sha = (buf: Buffer) => createHash("sha256").update(buf).digest("hex");

const selectPacks = (): string[] => {
  const wanted = (env.WHMM_FIDELITY_PACKS ?? "db.pack,local_en.pack")
    .split(",")
    .map((name) => name.trim())
    .filter(Boolean);
  if (wanted.includes("all")) return fs.readdirSync(dataDir).filter((name) => name.toLowerCase().endsWith(".pack"));
  return wanted.filter((name) => fs.existsSync(path.join(dataDir, name)));
};

// Opt-in: WHMM_FIDELITY=1. Reads game packs read-only and never writes anything. The TypeScript reference is gone, so
// this checks that every compressed entry decodes, the sync and async paths agree, and the output is deterministic.
describe.skipIf(!enabled)("native decompression on real packs", () => {
  it(
    "decodes every compressed entry identically on the sync and async paths",
    async () => {
      const binding = getNativeBinding()!;
      const started = Date.now();
      let entries = 0;
      let bytes = 0;
      const problems: string[] = [];
      for (const name of selectPacks()) {
        const pack = readPackIndex(path.join(dataDir, name), { game: "wh3" });
        for (const entry of pack.entries) {
          if (!entry.is_compressed) continue;
          const raw = readRawPayload(pack, entry);
          const label = `${name}:${entry.name}`;
          try {
            const viaWrapper = await decompressPackedPayload(raw, label, 1024 ** 3);
            const viaSync = binding.decompressPackedPayloadSync(raw, 1024 ** 3);
            const viaAsync = await binding.decompressPackedPayloadAsync(raw, 1024 ** 3);
            if (sha(viaWrapper) !== sha(viaSync) || sha(viaSync) !== sha(viaAsync))
              problems.push(`${label}: paths differ`);
            bytes += viaWrapper.length;
          } catch (error) {
            problems.push(`${label}: ${(error as Error).message}`);
          }
          entries++;
        }
      }
      console.log(
        `[fidelity] entries=${entries} problems=${problems.length} MiB=${(bytes / 1048576).toFixed(0)} ms=${Date.now() - started}`,
      );
      expect(problems.slice(0, 20)).toEqual([]);
    },
    30 * 60 * 1000,
  );
});
