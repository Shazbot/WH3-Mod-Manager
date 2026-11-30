import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vitest";

import { getNativeBinding } from "../src/native/loader";
import { decompress } from "../src/native/zstd";
import {
  decodeVanillaPackFilesCache,
  decodeVanillaPackFilesCacheRecord,
  indexVanillaPackFilesCache,
} from "../src/vanillaPackFilesCacheFormat";
import {
  collectVanillaFilesMatching,
  collectVanillaFilesUnderPrefix,
  collectVanillaPackTreeChildren,
  collectVanillaPackTreeChildrenPageFromFlat,
  decodeVanillaPackIndex,
  findVanillaPackContaining,
  searchVanillaPackFileTree,
  type VanillaPackIndexIdentity,
} from "../src/vanillaPackIndex/format";
import { parseDBTablePath } from "../src/utility/packFileHelpers";
import { firstDifference, wellFormed } from "./helpers/vanillaCacheParity";
import { prng } from "./helpers/vanillaPackCacheFixtures";
import { commands, dumpRustIndex, dumpTsIndex, type IndexProbes } from "./helpers/vanillaPackCacheParity";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const binding = getNativeBinding();
const cacheDir = path.join(env.APPDATA ?? "", "wh3mm");
const indexFile = path.join(cacheDir, "vanilla-pack-index-wh3.bin");
const filesFile = path.join(cacheDir, "vanilla-pack-files-cache.bin");
const enabled = env.WHMM_FIDELITY === "1" && !!binding;

const ms = (value: number) => `${value.toFixed(0)} ms`;
const timed = async <T>(fn: () => Promise<T> | T): Promise<[T, number]> => {
  const start = performance.now();
  const value = await fn();
  return [value, performance.now() - start];
};

// Opt-in: WHMM_FIDELITY=1. Reads the user's real vanilla pack index and pack files cache (%APPDATA%\wh3mm) read-only,
// with the TypeScript readers and the Rust ones, and requires identical results for every query type and every record.
describe.skipIf(!enabled)("Rust vanilla pack readers on the real caches", () => {
  it.skipIf(!fs.existsSync(indexFile))(
    "WVPI: every query type over real prefixes and paths equals the TypeScript reader's",
    { timeout: 1_800_000 },
    async () => {
      const c = commands();
      await c.nativeStatus({}); // start the backend before timing
      const compressed = fs.readFileSync(indexFile);

      const [raw, inflateMs] = await timed(async () => Buffer.from(await decompress(compressed)));
      const [tsIndex, tsDecodeMs] = await timed(() => decodeVanillaPackIndex(raw));
      expect(tsIndex).toBeDefined();
      const identity = tsIndex!.identity as VanillaPackIndexIdentity;
      const [opened, rustOpenMs] = await timed(() => c.vanillaPackIndexOpen({ path: indexFile, identity }));
      expect(opened.status).toBe("ready");

      const every = [...collectVanillaFilesUnderPrefix(tsIndex!, "").keys()];
      const random = prng(2024);
      const sampled = Array.from({ length: 1000 }, () => every[Math.floor(random() * every.length)]);
      const folders = new Set<string>();
      for (const file of every) {
        const parts = file.split("\\");
        for (let depth = 1; depth < Math.min(parts.length, 3); depth++) folders.add(parts.slice(0, depth).join("\\"));
      }
      const top = [...folders].filter((f) => !f.includes("\\"));
      const nested = [...folders].filter((f) => f.includes("\\"));
      const pick = <T>(list: T[], n: number) =>
        Array.from({ length: n }, () => list[Math.floor(random() * list.length)]);
      const probes: IndexProbes = {
        files: [
          ...sampled,
          ...sampled.slice(0, 200).map((f) => f.toUpperCase().replaceAll("\\", "/")),
          "nothing\\here",
        ],
        // every folder walk below is a rank range; the biggest ones (db\, text\, "") return hundreds of thousands
        prefixes: ["", ...top, ...top.map((f) => `${f}\\`), ...pick(nested, 60)],
        trees: [
          { prefix: "", offset: 0, limit: 1000 },
          ...top.flatMap((prefix) => [
            { prefix, offset: 0, limit: 50 },
            { prefix, offset: 20, limit: 1000 },
            { prefix, offset: 0, limit: 100000, filter: { excludeFilePrefixes: ["db\\"], excludeBranches: ["db"] } },
          ]),
          ...pick(nested, 80).map((prefix) => ({ prefix, offset: 0, limit: 200 })),
        ],
        searches: [
          { query: "icon" },
          { query: "ICON", maxResults: 50 },
          { query: ".rigid_model_v2", maxResults: 5000 },
          { query: "wh3_main" },
          { query: "campaign", maxResults: 100000 },
          { query: "zzzznothing" },
          { query: "units_tables", filter: { excludeFilePrefixes: ["db\\"] } },
          ...pick(every, 10).map((p) => ({ query: p.split("\\").at(-1) as string })),
        ],
        matchings: [
          { suffixes: [".rigid_model_v2"] },
          { suffixes: [".lua", ".xml"], prefixes: ["script\\"] },
          { fileNames: ["main.lua", "campaign.lua"] },
          { contains: ["wh3_main_emp"] },
        ],
        select: {
          files: pick(every, 40),
          prefixes: ["db\\", "ui\\", "text\\"],
          packPaths: (tsIndex!.packNames as string[]).map((n) => `C:\\x\\data\\${n}`).concat(["C:\\mods\\m.pack"]),
          vanillaPackNames: (tsIndex!.packNames as string[]).map((n) => n.toLowerCase()),
        },
      };

      const [ts, tsQueryMs] = await timed(() => dumpTsIndex(raw, probes, identity));
      const [rust, rustQueryMs] = await timed(() => dumpRustIndex(indexFile, probes, identity));
      expect(ts.status).toBe("ready");
      expect(firstDifference(wellFormed(ts), rust)).toBeUndefined();

      // Per query type, one representative call each (warm: the index is open on both sides).
      const operations: Array<[string, () => unknown, () => Promise<unknown>]> = [
        [
          "1000 finds",
          () => sampled.map((f) => findVanillaPackContaining(tsIndex!, f)),
          () => c.vanillaPackIndexFind({ path: indexFile, files: sampled }),
        ],
        [
          'files under ""',
          () => collectVanillaFilesUnderPrefix(tsIndex!, ""),
          () => c.vanillaPackIndexFilesUnderPrefix({ path: indexFile, prefix: "" }),
        ],
        [
          "tree page (root, 1000)",
          () => collectVanillaPackTreeChildrenPageFromFlat(tsIndex!, "", 0, 1000),
          () => c.vanillaPackIndexTreeChildren({ path: indexFile, prefix: "", offset: 0, limit: 1000 }),
        ],
        [
          'search "icon"',
          () => searchVanillaPackFileTree(tsIndex!, "icon", 1000),
          () => c.vanillaPackIndexSearch({ path: indexFile, query: "icon", maxResults: 1000 }),
        ],
        [
          'search "zzzznothing" (full scan)',
          () => searchVanillaPackFileTree(tsIndex!, "zzzznothing", 1000),
          () => c.vanillaPackIndexSearch({ path: indexFile, query: "zzzznothing", maxResults: 1000 }),
        ],
        [
          "viewer tree (root, hide valid DB/LOC entries)",
          () =>
            collectVanillaPackTreeChildren(
              tsIndex!,
              "",
              (filePath) => parseDBTablePath(filePath) == undefined,
              (folderPath) => folderPath !== "db" && folderPath !== "unusedtables",
            ),
          () =>
            c.vanillaPackIndexTreeChildrenAll({
              path: indexFile,
              prefix: "",
              filter: { excludeViewerTables: true, excludeBranches: ["db", "unusedtables"] },
            }),
        ],
        [
          'viewer search "loc" (full scan, hide valid LOC entries)',
          () => searchVanillaPackFileTree(tsIndex!, "loc", 1000, (filePath) => parseDBTablePath(filePath) == undefined),
          () =>
            c.vanillaPackIndexSearch({
              path: indexFile,
              query: "loc",
              maxResults: 1000,
              filter: { excludeViewerTables: true },
            }),
        ],
        [
          "files matching .rigid_model_v2",
          () => collectVanillaFilesMatching(tsIndex!, (p) => p.endsWith(".rigid_model_v2")),
          () => c.vanillaPackIndexFilesMatching({ path: indexFile, suffixes: [".rigid_model_v2"] }),
        ],
      ];
      const lines: string[] = [];
      for (const [name, tsCall, rustCall] of operations) {
        const [, tsMs] = await timed(tsCall);
        const [, rustMs] = await timed(rustCall);
        lines.push(`${name}: TS ${ms(tsMs)}, Rust ${ms(rustMs)}`);
      }
      console.log(`WVPI per query (Rust incl. JSON round trip): ${lines.join("; ")}`);

      // A stale identity is a miss on both sides.
      const stale = { ...identity, manifestSize: identity.manifestSize + 1 };
      expect((await c.vanillaPackIndexOpen({ path: indexFile, identity: stale })).status).toBe("miss");

      console.log(
        `WVPI ${every.length} files, ${tsIndex!.packNames.length} packs: ` +
          `TS inflate ${ms(inflateMs)} + decode ${ms(tsDecodeMs)}; Rust open (read + inflate + decode) ${ms(rustOpenMs)}; ` +
          `all probes (${probes.files.length} finds, ${probes.prefixes.length} prefixes, ${probes.trees.length} tree pages, ` +
          `${probes.searches.length} searches, ${probes.matchings.length} matchings): TS ${ms(tsQueryMs)}, Rust ${ms(rustQueryMs)} (incl. open)`,
      );
    },
  );

  it.skipIf(!fs.existsSync(filesFile))(
    "WVFC: the directory, every pack record and the full-decode verdict equal the TypeScript reader's",
    { timeout: 1_800_000 },
    async () => {
      const c = commands();
      await c.nativeStatus({});
      const compressed = fs.readFileSync(filesFile);
      const [raw, inflateMs] = await timed(async () => Buffer.from(await decompress(compressed)));
      const [directory, tsIndexMs] = await timed(() => indexVanillaPackFilesCache(raw));
      expect(directory).toBeDefined();
      const [opened, rustOpenMs] = await timed(() => c.vanillaPackFilesCacheOpen({ path: filesFile }));
      if (opened.status !== "ready") throw new Error("expected ready");
      expect(opened.packs.map((p) => p.packPath)).toEqual([...directory!.keys()]);

      let tsRecordMs = 0;
      let rustRecordMs = 0;
      let files = 0;
      for (const record of directory!.values()) {
        const [entry, tsMs] = await timed(() => decodeVanillaPackFilesCacheRecord(raw, record));
        const [rust, rustMs] = await timed(() =>
          c.vanillaPackFilesCachePack({ path: filesFile, packPath: record.packPath }),
        );
        tsRecordMs += tsMs;
        rustRecordMs += rustMs;
        expect(entry).toBeDefined();
        const expected =
          entry!.packHeader === undefined
            ? { kind: "namesOnly", packedFileNames: entry!.packedFileNames }
            : {
                kind: "expanded",
                header: [...entry!.packHeader.header],
                byteMask: entry!.packHeader.byteMask,
                refFileCount: entry!.packHeader.refFileCount,
                packFileIndexSize: entry!.packHeader.pack_file_index_size,
                packFileCount: entry!.packHeader.pack_file_count,
                headerBuffer: [...entry!.packHeader.header_buffer],
                dependencyPacks: entry!.dependencyPacks,
                packedFiles: entry!.packedFiles!.map((f) => ({
                  name: f.name,
                  fileSize: f.file_size,
                  startPos: f.start_pos,
                  isCompressed: f.is_compressed,
                })),
              };
        files += entry!.packedFiles?.length ?? entry!.packedFileNames?.length ?? 0;
        const difference = firstDifference(
          wellFormed({
            ...expected,
            packPath: record.packPath,
            size: entry!.size,
            lastChangedLocal: entry!.lastChangedLocal,
          }),
          rust,
        );
        if (difference) throw new Error(`${record.packPath}: ${difference}`);
      }

      const [full, tsFullMs] = await timed(() => decodeVanillaPackFilesCache(raw));
      const [validation, rustFullMs] = await timed(() => c.vanillaPackFilesCacheValidate({ path: filesFile }));
      expect(validation.valid).toBe(!!full);
      expect(validation.entryCount).toBe(Object.keys(full!.entries).length);
      expect(validation.fileCount).toBe(files);

      console.log(
        `WVFC ${directory!.size} packs, ${files} packed files: TS inflate ${ms(inflateMs)} + directory ${ms(tsIndexMs)}; ` +
          `Rust open (read + inflate + directory) ${ms(rustOpenMs)}; all records decoded: TS ${ms(tsRecordMs)}, ` +
          `Rust ${ms(rustRecordMs)} (incl. JSON); full decode TS ${ms(tsFullMs)}, Rust validate ${ms(rustFullMs)}`,
      );
      await c.vanillaCacheClose({ path: filesFile });
    },
  );
});
