import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vitest";
import { decompressPackedPayloadNative, decompressPackedPayloadTs } from "../../src/packCore/compression";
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

// Opt-in: WHMM_FIDELITY=1. Reads game packs read-only and never writes anything.
describe.skipIf(!enabled)("TS vs native decompression fidelity on real packs", () => {
  it("produces identical bytes for every compressed entry", async () => {
    const binding = getNativeBinding()!;
    const started = Date.now();
    let entries = 0;
    const mismatches: string[] = [];
    for (const name of selectPacks()) {
      const packPath = path.join(dataDir, name);
      const pack = readPackIndex(packPath, { game: "wh3" });
      for (const entry of pack.entries) {
        if (!entry.is_compressed) continue;
        const raw = readRawPayload(pack, entry);
        const label = `${name}:${entry.name}`;
        const [ts, native] = await Promise.all([
          decompressPackedPayloadTs(raw, label).then((b) => sha(b), (e: Error) => `error:${e.message}`),
          decompressPackedPayloadNative(binding, raw, label, 1024 ** 3).then((b) => sha(b), (e: Error) => `error:${e.message}`),
        ]);
        entries++;
        if (ts !== native) mismatches.push(label);
      }
    }
    console.log(`[fidelity] entries=${entries} mismatches=${mismatches.length} ms=${Date.now() - started}`);
    expect(mismatches.slice(0, 20)).toEqual([]);
  }, 30 * 60 * 1000);
});
