// Opt-in S9-4 real-data fidelity run (`WHMM_FIDELITY=1`): the installed WH3 is read only and every cache is written to a
// temp userData. A Rust-built WDBC / WLCC must decode equal to the TS-built ones, and the TS identity must equal the Rust
// identity for the real db.pack and loc packs. The TS stores run with the binding hidden from `getNativeBinding`, the Rust ones
// through the addon, in two fresh module graphs of one process.
import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, expect, it, vi } from "vitest";

import { GAME_DIR, resolveCompatPackPaths } from "./helpers/compatPacks";
import { firstDifference } from "./helpers/vanillaCacheParity";
import { asWritable } from "./helpers/writableAppData";

const state = vi.hoisted(() => ({ userData: "", tsStores: false }));
// The TS stores build through `requireNativeBinding` (the Rust builder), so `WHMM_NATIVE=off` cannot run them. Hiding the
// binding from `getNativeBinding` alone makes `store.ts` / `main.ts` take their TypeScript identity, framing and publish.
vi.mock("../src/native/loader", async (importOriginal) => {
  const original = await importOriginal<typeof import("../src/native/loader")>();
  return { ...original, getNativeBinding: () => (state.tsStores ? undefined : original.getNativeBinding()) };
});
vi.mock("electron", () => ({ app: { getPath: () => state.userData } }));
vi.unmock("../src/packsDataLoader");
vi.mock("electron-is-dev", () => ({ default: false }));
vi.mock("electron-log/main", () => {
  const log = Object.assign(() => undefined, {
    initialize: () => undefined,
    transports: { file: {}, console: {} },
    errorHandler: { startCatching: () => undefined },
    functions: {},
    scope: () => log,
    info: () => undefined,
    warn: () => undefined,
    error: () => undefined,
    debug: () => undefined,
    log: () => undefined,
  });
  return { default: log };
});

const enabled = process.env.WHMM_FIDELITY === "1";
const dataFolder = path.join(GAME_DIR, "data");
const tempRoot = path.join(os.tmpdir(), `s9-4-fidelity-${process.pid}`);

afterAll(() => {
  if (enabled) fs.rmSync(tempRoot, { recursive: true, force: true });
});

const configure = async (native: boolean, userData: string, allVanillaPackNames: string[]) => {
  vi.resetModules();
  state.tsStores = !native;
  fs.mkdirSync(userData, { recursive: true });
  state.userData = userData;
  const appData = (await import("../src/appData")).default;
  asWritable(appData).currentGame = "wh3";
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: GAME_DIR,
    dataFolder,
    contentFolder: "K:\\SteamLibrary\\steamapps\\workshop\\content\\1142710",
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  };
  asWritable(appData).allVanillaPackNames = new Set(allVanillaPackNames);
  appData.packsData = [];
  await (await import("../src/schema")).initializeAllSchemaForGame("wh3");
};

const toArray = (value: unknown) => (value ? Array.from(value as ArrayLike<unknown>) : value);
const digest = (hash: ReturnType<typeof createHash>, ...parts: unknown[]) => hash.update(JSON.stringify(parts) + "\n");

it.skipIf(!enabled)(
  "S9-4 fidelity: Rust-built WDBC and WLCC equal the TS-built ones on the installed WH3",
  async () => {
    const { allVanillaPackNames } = resolveCompatPackPaths();
    const rustUser = path.join(tempRoot, "rust");
    const tsUser = path.join(tempRoot, "ts");

    // ---- Rust (addon on)
    await configure(true, rustUser, allVanillaPackNames);
    const native = await import("../src/vanillaCacheNative");
    const packs = await import("../src/vanillaLocCache/packs");
    const packPaths = packs.getVanillaLocalisationPackPaths(allVanillaPackNames, "en", dataFolder);
    expect(packPaths.length).toBeGreaterThan(0);
    const rustDb = await native.ensureNativeVanillaDbCache("wh3");
    expect(rustDb.result.status, JSON.stringify(rustDb.result)).toBe("built");
    const rustLoc = await native.ensureNativeVanillaLocCache({ game: "wh3", packPaths, order: "gui" });
    expect(rustLoc.status, JSON.stringify(rustLoc)).toBe("built");
    const rustDbPath = rustDb.path!;
    const rustLocPath = rustLoc.path!;

    // ---- TS (addon off)
    await configure(false, tsUser, allVanillaPackNames);
    const dbStore = await import("../src/vanillaDbCache/store");
    const locStore = await import("../src/vanillaLocCache/store");
    const locIdentity = await import("../src/vanillaLocCache/identity");
    const locSource = await import("../src/vanillaLocCache/exactSource");
    const tsDbReader = await dbStore.getVanillaDbCacheReader();
    expect(tsDbReader).toBeTruthy();
    const tsDbPath = dbStore.getVanillaDbCacheFilePath("wh3");
    const tsMeta = tsDbReader!.meta;
    const packSet = locSource.indexExactVanillaLocPackSet(packPaths, "wh3", "gui");
    const tsLocReader = await locStore.openOrBuildVanillaLocCache({
      userDataPath: tsUser,
      game: "wh3",
      packPaths,
      sourceFormat: locSource.VANILLA_LOC_CACHE_EXACT_SOURCE_FORMAT,
      decoderRevision: locSource.VANILLA_LOC_CACHE_DECODER_REVISION,
      orderFingerprint: packSet.orderFingerprint,
      packSet,
    });
    expect(tsLocReader).toBeTruthy();
    const tsLocPath = locIdentity.getVanillaLocCacheFilePath(tsUser, "wh3", packPaths);
    const tsLocIdentity = locIdentity.getVanillaLocCacheIdentity("wh3", packPaths);

    // ---- Identity: the TS identity equals the Rust one.
    const dbRead = await import("../src/vanillaDbCache/read");
    const locRead = await import("../src/vanillaLocCache/read");
    const rustDbReader = dbRead.openVanillaDbCache(dbRead.createFileSource(rustDbPath))!;
    expect(rustDbReader).toBeTruthy();
    const rustMeta = rustDbReader.meta;
    expect(firstDifference(rustMeta, tsMeta)).toBeUndefined();
    const id = rustDb.result.identity!;
    expect(id.dbPackPath).toBe(tsMeta.dbPackPath);
    expect(id.dbPackSize).toBe(tsMeta.dbPackSize);
    expect(id.dbPackMtimeMs).toBe(tsMeta.dbPackMtimeMs);
    expect([id.dbPackMtimeNs, id.dbPackCtimeNs, id.dbPackDev, id.dbPackIno]).toEqual([
      tsMeta.dbPackMtimeNs,
      tsMeta.dbPackCtimeNs,
      tsMeta.dbPackDev,
      tsMeta.dbPackIno,
    ]);
    expect(id.schemaHash).toBe(tsMeta.schemaHash);
    expect(rustLoc.identity).toBe(tsLocIdentity);
    const rustLocId = fs.readFileSync(`${rustLocPath}.id`, "utf8");
    const tsLocId = fs.readFileSync(`${tsLocPath}.id`, "utf8");
    expect(rustLocId).toBe(tsLocId);
    expect(path.basename(rustLocPath)).toBe(path.basename(tsLocPath));

    // ---- Decoded WDBC content: every table, every column.
    const paths = rustDbReader.listTablePaths();
    expect(paths).toEqual(tsDbReader!.listTablePaths());
    expect(paths.length).toBeGreaterThan(100);
    let columns = 0;
    for (const table of paths) {
      const a = rustDbReader.getTableMeta(table)!;
      const b = tsDbReader!.getTableMeta(table)!;
      expect(firstDifference(a, b, table)).toBeUndefined();
      for (const column of new Set(a.columns.map((c) => c.name))) {
        columns++;
        for (const [read, label] of [
          [(r: typeof rustDbReader) => r.getColumnStrings(table, column), "strings"],
          [(r: typeof rustDbReader) => r.getColumnNumbers(table, column), "numbers"],
          [(r: typeof rustDbReader) => r.getColumnI64Strings(table, column), "i64"],
        ] as const) {
          const left = read(rustDbReader);
          const right = read(tsDbReader!);
          const diff = firstDifference(toArray(left), toArray(right), `${table}.${column}.${label}`);
          if (diff) throw new Error(diff);
        }
      }
    }

    // ---- Decoded WLCC content: every entry with its provenance, then a hash per side.
    const summary = (file: string) => {
      const reader = locRead.openVanillaLocCache(locRead.createFileSource(file))!;
      expect(reader).toBeTruthy();
      const hash = createHash("sha256");
      let count = 0;
      reader.forEachEntry((key, value, rank, sourceLabel, rowIndex) => {
        count++;
        digest(hash, key, value, rank, sourceLabel ?? null, rowIndex ?? null);
      });
      const out = { count, declared: reader.count, complete: reader.hasCompleteProvenance, sha256: hash.digest("hex") };
      reader.close();
      return out;
    };
    const rustLocSummary = summary(rustLocPath);
    const tsLocSummary = summary(tsLocPath);
    expect(rustLocSummary).toEqual(tsLocSummary);
    expect(rustLocSummary.count).toBeGreaterThan(1000);

    console.log(
      `S9-4 fidelity: wdbc ${paths.length} tables / ${columns} columns equal; wlcc ${rustLocSummary.count} entries equal ` +
        `(sha256 ${rustLocSummary.sha256.slice(0, 12)}); wdbc bytes ${fs.statSync(rustDbPath).size} (rust) vs ` +
        `${fs.statSync(tsDbPath).size} (ts); wlcc bytes ${fs.statSync(rustLocPath).size} vs ${fs.statSync(tsLocPath).size}; ` +
        `identity equal (db ${id.schemaHash.slice(0, 8)}, loc ${tsLocIdentity.slice(0, 8)}); .id text byte-equal`,
    );
    rustDbReader.close();
    tsDbReader!.close();
    tsLocReader!.close();
  },
  1_800_000,
);
