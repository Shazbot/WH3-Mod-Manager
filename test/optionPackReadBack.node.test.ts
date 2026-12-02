import { readFile } from "node:fs/promises";
import path from "node:path";
import { describe, expect, it, vi } from "vitest";

import { emptyMovie } from "../src/helperPackData";
import { readPack } from "../src/packFileSerializer";
import { gameToIntroMovies, supportsCompression } from "../src/supportedGames";

vi.mock("../src/native/zstd", () => ({
  decompress: vi.fn(async (input: Uint8Array) => input),
}));
vi.mock("electron-is-dev", () => ({
  default: false,
}));

/**
 * The older-game (no per-entry compression byte) option pack goldens must be valid packs: `readPack` with that game
 * reads back the names, sizes and bytes the writer put in. The old writer counted the missing flag byte in the index
 * size, so these packs were rejected ("payload for entry N ends beyond file size").
 */
const FIXTURE_DIR = path.join(__dirname, "fixtures", "optionPack");
type ManifestCase = {
  id: string;
  game: "wh3" | "attila" | "shogun2" | "threeKingdoms";
  options: Record<string, boolean>;
  luaSocketLoader?: string;
  file: string;
  size: number;
};
const readManifest = async (name: string) =>
  JSON.parse(await readFile(path.join(FIXTURE_DIR, name), "utf8")) as ManifestCase[];

describe("older-game launch option pack goldens read back", () => {
  it("covers attila and shogun2 cases", async () => {
    const cases = [...(await readManifest("manifest.json")), ...(await readManifest("manifest-games.json"))];
    const older = cases.filter((c) => !supportsCompression[c.game]);
    expect(older.map((c) => c.id).sort()).toEqual(["attila-combo", "attila-script-logging", "shogun2-script-logging"]);
  });

  for (const manifestName of ["manifest.json", "manifest-games.json"]) {
    it(`reads back every no-flag-byte case of ${manifestName}`, async () => {
      for (const input of (await readManifest(manifestName)).filter((c) => !supportsCompression[c.game])) {
        const filePath = path.join(FIXTURE_DIR, input.file);
        const bytes = await readFile(filePath);
        const pack = await readPack(filePath, {
          skipParsingTables: true,
          skipVanillaIndexCache: true,
          game: input.game,
        });
        const expected: Array<[string, Buffer]> = [];
        if (input.luaSocketLoader)
          expected.push(["script\\_lib\\mod\\whmm_luasocket_late_loader.lua", Buffer.from(input.luaSocketLoader)]);
        if (input.options.isSkipIntroMoviesEnabled)
          for (const movie of gameToIntroMovies[input.game]) expected.push([movie, Buffer.from(emptyMovie)]);
        if (input.options.isScriptLoggingEnabled) expected.push(["script\\enable_console_logging", Buffer.from([0])]);
        expect(pack.packedFiles.length, input.id).toBe(expected.length);
        // The data section follows the index in entry order, with no gap and nothing left over.
        const byName = new Map(pack.packedFiles.map((f) => [f.name, f]));
        let position = bytes.length - expected.reduce((sum, [, data]) => sum + data.length, 0);
        for (const [name, data] of expected) {
          const entry = byName.get(name);
          expect(entry, `${input.id} ${name}`).toBeDefined();
          expect(entry!.file_size, `${input.id} ${name}`).toBe(data.length);
          expect(entry!.start_pos, `${input.id} ${name}`).toBe(position);
          expect(
            bytes.subarray(entry!.start_pos, entry!.start_pos + entry!.file_size).equals(data),
            `${input.id} ${name}`,
          ).toBe(true);
          position += data.length;
        }
      }
    });
  }
});
