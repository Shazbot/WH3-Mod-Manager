import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import * as fsSync from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { createBackendCommands } from "../../src/backend/client";
import { createNativeBackend } from "../../src/backend/native";
import { getNativeBinding } from "../../src/native/loader";
import { readPackHeader } from "../../src/packFileHandler";
import { parseLoadOrderRulesFile } from "../../src/utility/loadOrderRulesFile";

const nativeAvailable = !!getNativeBinding();
const realData =
  process.env.WHMM_PACK_METADATA_GAME_DATA ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
const runRealCorpus = process.env.WHMM_PACK_METADATA_REAL === "1" && nativeAvailable;
const roots: string[] = [];

afterEach(async () => {
  await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

const buildPack = () => {
  const entries = [
    { name: "whmm\\load_order.whmm", data: Buffer.from("BEFORE other.pack\n", "utf8") },
    { name: "db\\units_tables\\unit", data: Buffer.from([1, 2, 3]) },
    { name: "whmmflows\\example.json", data: Buffer.from("{}", "utf8") },
  ];
  const index = Buffer.concat(
    entries.map(({ name, data }) => {
      const metadata = Buffer.alloc(5);
      metadata.writeInt32LE(data.length, 0);
      metadata.writeUInt8(0, 4);
      return Buffer.concat([metadata, Buffer.from(name, "utf8"), Buffer.from([0])]);
    }),
  );
  const header = Buffer.alloc(28);
  header.write("PFH5", 0, "ascii");
  header.writeInt32LE(0, 4);
  header.writeInt32LE(0, 8);
  header.writeInt32LE(0, 12);
  header.writeInt32LE(entries.length, 16);
  header.writeInt32LE(index.length, 20);
  header.writeInt32LE(0x7fffffff, 24);
  return Buffer.concat([header, index, ...entries.map((entry) => entry.data)]);
};

describe.skipIf(!nativeAvailable)("native pack metadata commands", () => {
  it("matches TypeScript header/rule goldens and customizable table order", async () => {
    const root = await mkdtemp(path.join(tmpdir(), "whmm-pack-metadata-"));
    roots.push(root);
    const userDataPath = path.join(root, "userData");
    const packPath = path.join(root, "metadata.pack");
    await writeFile(packPath, buildPack());
    const backend = createNativeBackend(
      () => undefined,
      () => undefined,
    );
    const commands = createBackendCommands((name, argsJson, requestId) =>
      backend.command(name, argsJson, requestId ?? null),
    );

    try {
      const [tsHeader, native] = await Promise.all([
        readPackHeader(packPath, true),
        commands.packHeadersScan({ game: "wh3", userDataPath, paths: [packPath] }),
      ]);
      const nativeHeader = native.headers[0];
      expect(nativeHeader).toMatchObject(tsHeader);
      expect(native.loadOrderRules).toEqual([
        {
          path: packPath,
          rules: parseLoadOrderRulesFile("BEFORE other.pack\n", "metadata.pack").rules,
        },
      ]);

      const custom = await commands.customizableModsScan({
        game: "wh3",
        userDataPath,
        tables: ["units_tables"],
        packs: [{ path: packPath }],
      });
      expect(custom).toEqual([{ path: packPath, tables: ["db\\units_tables\\", "whmmflows\\"] }]);
      expect(await commands.customizableModsCacheCurrent({ userDataPath, paths: [packPath] })).toEqual([
        { path: packPath, current: true },
      ]);
      const packStat = await (await import("node:fs/promises")).stat(packPath);
      expect((await commands.packSignatureStat({ paths: [packPath] }))[0]).toMatchObject({
        path: packPath,
        size: packStat.size,
        lastChangedLocal: packStat.mtimeMs,
      });
    } finally {
      backend.releaseMemory?.();
    }
  });

  it.skipIf(!runRealCorpus)("matches installed WH3 manifest header metadata", async () => {
    const root = await mkdtemp(path.join(tmpdir(), "whmm-pack-metadata-real-"));
    roots.push(root);
    const userDataPath = path.join(root, "userData");
    const manifest = await readFile(path.join(realData, "manifest.txt"), "utf8");
    const paths = [
      ...new Set(
        manifest
          .split(/\r?\n/)
          .map((line) => line.match(/([^\s]+)/)?.[1])
          .filter((name): name is string => !!name && name.toLowerCase().endsWith(".pack"))
          .map((name) => path.join(realData, name))
          .filter((packPath) => {
            try {
              return fsSync.statSync(packPath).isFile();
            } catch {
              return false;
            }
          }),
      ),
    ];
    const backend = createNativeBackend(
      () => undefined,
      () => undefined,
    );
    const commands = createBackendCommands((name, argsJson, requestId) =>
      backend.command(name, argsJson, requestId ?? null),
    );
    try {
      const native = await commands.packHeadersScan({ game: "wh3", userDataPath, paths });
      expect(native.headers.map((header) => header.path)).toEqual(paths);
      for (const [index, packPath] of paths.entries()) {
        const tsHeader = await readPackHeader(packPath, true);
        expect({
          ...native.headers[index],
          loadOrderRulesFileName: native.headers[index].loadOrderRulesFileName ?? null,
        }).toEqual({
          ...tsHeader,
          loadOrderRulesFileName: tsHeader.loadOrderRulesFileName ?? null,
        });
      }
      console.log(`real installed WH3 header parity: ${paths.length} manifest packs`);
    } finally {
      backend.releaseMemory?.();
    }
  });
});
