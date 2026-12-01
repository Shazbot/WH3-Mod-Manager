import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vitest";
import { getNativeBinding } from "../../src/native/loader";
import { openNativePackReader, readPackIndexNative } from "../../src/packCore/nativePackReader";
import type { CorePack } from "../../src/packCore/types";
import { openRawPackReadSession, readPackIndex } from "../../src/packCore/packFile";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const dataDir = env.WHMM_GAME_DATA ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
const enabled = env.WHMM_FIDELITY === "1" && fs.existsSync(dataDir) && !!getNativeBinding();
const sha = (buf: Buffer) => createHash("sha256").update(buf).digest("hex");

const allPacks = () => fs.readdirSync(dataDir).filter((name) => name.toLowerCase().endsWith(".pack"));
const payloadPacks = (): string[] => {
  const wanted = (env.WHMM_FIDELITY_PACKS ?? "db.pack,local_en.pack")
    .split(",")
    .map((name) => name.trim())
    .filter(Boolean);
  if (wanted.includes("all")) return allPacks();
  return wanted.filter((name) => fs.existsSync(path.join(dataDir, name)));
};

// Opt-in: WHMM_FIDELITY=1. Opens game packs read-only and never writes anything.
describe.skipIf(!enabled)("native pack reader vs TS on real packs", () => {
  it(
    "index is deep-equal for every pack in data",
    () => {
      const started = Date.now();
      let entries = 0;
      let rejected = 0;
      const mismatches: string[] = [];
      const names = allPacks();
      for (const name of names) {
        const file = path.join(dataDir, name);
        // Packs the TS reader rejects must be rejected by Rust with the identical message.
        const settle = (run: () => unknown) => {
          try {
            return { ok: true, value: run() };
          } catch (error) {
            return { ok: false, message: (error as Error).message };
          }
        };
        const ts = settle(() => readPackIndex(file, { game: "wh3" }));
        const native = settle(() => readPackIndexNative(file, { game: "wh3" }));
        if (ts.ok) entries += (ts.value as CorePack).entries.length;
        else rejected++;
        try {
          expect(native).toEqual(ts);
        } catch {
          mismatches.push(name);
        }
      }
      console.log(
        `[fidelity] index packs=${names.length} entries=${entries} rejectedByBoth=${rejected} mismatches=${mismatches.length} ms=${Date.now() - started}`,
      );
      expect(mismatches).toEqual([]);
    },
    30 * 60 * 1000,
  );

  it(
    "payload sha256 matches for every entry of the selected packs",
    async () => {
      const started = Date.now();
      let entries = 0;
      const mismatches: string[] = [];
      for (const name of payloadPacks()) {
        const file = path.join(dataDir, name);
        const pack = readPackIndex(file, { game: "wh3" });
        const session = await openRawPackReadSession(pack);
        const reader = openNativePackReader(file, { game: "wh3" })!;
        try {
          for (let i = 0; i < pack.entries.length; i++) {
            const entry = pack.entries[i];
            const [ts, native] = await Promise.all([
              session.readPayload(entry).then(sha, (e: Error) => `error:${e.message}`),
              reader.readPayload(i).then(sha, (e: Error) => `error:${e.message}`),
            ]);
            entries++;
            if (ts !== native) mismatches.push(`${name}:${entry.name}`);
          }
        } finally {
          reader.close();
          await session.close();
        }
      }
      console.log(`[fidelity] payload entries=${entries} mismatches=${mismatches.length} ms=${Date.now() - started}`);
      expect(mismatches.slice(0, 20)).toEqual([]);
    },
    30 * 60 * 1000,
  );
});
