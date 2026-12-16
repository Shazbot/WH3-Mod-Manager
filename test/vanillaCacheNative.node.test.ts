import * as crypto from "node:crypto";
import * as fs from "node:fs/promises";
import * as fsSync from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import { getNativeBinding } from "../src/native/loader";
import { readPackIndex, writeRawPack } from "../src/packCore";
import { getCanonicalFileIdentity } from "../src/vanillaCacheIdentity";
import {
  VANILLA_DB_CACHE_DECODER_REVISION,
  VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT,
  type VanillaDbCacheIdentity,
} from "../src/vanillaDbCache/format";
import { buildVanillaDbCacheExact, selectVanillaDbTableEntries } from "../src/vanillaDbCache/exactBuild";
import type { VanillaDbCacheBuildProgress } from "../src/vanillaDbCache/progress";
import { createFileSource, openVanillaDbCache } from "../src/vanillaDbCache/read";
import { getSchemaFilePath } from "../src/schema";
import { getVanillaLocCacheFilePath } from "../src/vanillaLocCache/identity";
import {
  EXACT_VANILLA_LOC_DECODER_REVISION,
  EXACT_VANILLA_LOC_SOURCE_FORMAT,
  indexExactVanillaLocPackSet,
} from "../src/vanillaLocCache/exactSource";
import { closeVanillaLocCaches, openOrBuildVanillaLocCache } from "../src/vanillaLocCache/store";
import { dumpRustDb, dumpRustLoc, dumpTsDb, dumpTsLoc } from "./helpers/vanillaCacheParity";
import { locTable, metadata, i32, versionBlock } from "./helpers/vanillaCacheSynthetic";
import wdbcStoreInput from "./fixtures/cacheParity/wdbc/store/input.json";
import wdbcStoreGolden from "./fixtures/cacheParity/wdbc/store/golden.json";

/**
 * The Rust-owned WDBC and WLCC stores through the main-process adapter (`vanillaCacheNative.ts`): the addon builds, TS
 * readers and the TS pipeline read what it wrote, and TS-written files open as current in Rust without a rebuild. The
 * parity of the formats themselves is in `cacheParity.node.test.ts`. Isolated userData; nothing under %APPDATA%. The app
 * state (game, data folder, user data folder, schema folder) is Rust's, booted for each test the way the app starts it
 * (`test/helpers/rustAppState.ts`), and build progress reaches a fake main window the way it reaches the real one.
 */
const state = vi.hoisted(() => ({ userData: "" }));
vi.mock("electron", () => ({ app: { getPath: () => state.userData, getVersion: () => "0.0.0" } }));

const addon = !!getNativeBinding();
let root = "";

const progress: VanillaDbCacheBuildProgress[] = [];
/** A main window that records the progress card's channel. */
const fakeMainWindow = {
  isDestroyed: () => false,
  webContents: {
    isDestroyed: () => false,
    send: (channel: string, payload: unknown) => {
      if (channel === "vanillaDbCacheBuildProgress") progress.push(payload as VanillaDbCacheBuildProgress);
    },
  },
};
/** Events reach the JS thread asynchronously: let the ones sent before the call resolved arrive. */
const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 50));

/** A fresh Rust app state for this test (the module registry is reset first, as `bootRustAppState` requires). */
const bootRust = async (userData: string, dataFolder?: string) => {
  vi.resetModules();
  progress.length = 0;
  state.userData = userData;
  const { bootRustAppState } = await import("./helpers/rustAppState");
  await bootRustAppState({
    userDataDir: userData,
    fields: { currentGame: "wh3", gamesToGameFolderPaths: dataFolder ? { wh3: { dataFolder } } : {} },
    mainWindow: fakeMainWindow,
  });
};

afterEach(async () => {
  closeVanillaLocCaches();
  if (root) await fs.rm(root, { recursive: true, force: true });
  root = "";
});

const sha1 = (bytes: Buffer) => crypto.createHash("sha1").update(bytes).digest("hex");

const setupDb = async () => {
  root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-native-cache-"));
  const userData = path.join(root, "userdata");
  const dataFolder = path.join(root, "data");
  await fs.mkdir(userData);
  await fs.mkdir(dataFolder);
  await bootRust(userData, dataFolder);
  const { DBNameToDBVersions, initializeAllSchemaForGame } = await import("../src/schema");
  await initializeAllSchemaForGame("wh3");
  const schema = DBNameToDBVersions.wh3[wdbcStoreInput.dbName]?.find(
    (version) =>
      version.version === wdbcStoreInput.schemaVersion &&
      version.fields.length === 1 &&
      version.fields[0].field_type === wdbcStoreInput.fieldType,
  );
  if (!schema) throw new Error("The bundled WH3 schema fixture changed");
  const dbPackPath = path.join(dataFolder, "db.pack");
  const tableBytes = Buffer.concat([
    versionBlock(schema.version),
    Buffer.from([1]),
    i32(1),
    i32(wdbcStoreInput.rowValue),
  ]);
  await writeRawPack(dbPackPath, [{ name: wdbcStoreInput.tablePath, buffer: tableBytes }], metadata);
  await fs.utimes(dbPackPath, wdbcStoreInput.dbPackMtimeSeconds, wdbcStoreInput.dbPackMtimeSeconds);
  return { userData, dataFolder, dbPackPath, schema };
};

describe.skipIf(!addon)("Rust-owned WDBC through the adapter", () => {
  it("builds with progress, opens without it, and cross-reads with the TS reader and pipeline", async () => {
    const { userData, dbPackPath } = await setupDb();
    const adapter = await import("../src/vanillaCacheNative");
    const store = await import("../src/vanillaDbCache/store");
    const cachePath = path.join(userData, "vanilla-db-cache-wh3.bin");

    const built = await adapter.ensureNativeVanillaDbCache("wh3");
    expect(built.result.status).toBe("built");
    expect(built.path).toBe(cachePath);
    expect(store.getVanillaDbCacheFilePath("wh3")).toBe(cachePath);
    await settle();
    expect(progress.map((event) => event.phase)).toEqual(
      expect.arrayContaining(["indexing", "parsing", "encoding", "validating", "writing", "complete"]),
    );
    expect(progress.at(-1)).toMatchObject({ phase: "complete", percent: 100, status: "complete", game: "wh3" });
    expect(progress.every((event) => /^wh3-\d+$/.test(event.buildId) && event.kind === undefined)).toBe(true);

    // The identity stamps equal Node's.
    const source = getCanonicalFileIdentity(dbPackPath)!;
    const identity = built.result.identity!;
    expect(identity).toMatchObject({
      game: "wh3",
      dbPackPath: source.path,
      dbPackSize: Number(source.size),
      dbPackMtimeMs: source.mtimeMs,
      dbPackMtimeNs: source.mtimeNs.toString(10),
      dbPackCtimeNs: source.ctimeNs.toString(10),
      dbPackDev: source.dev.toString(10),
      dbPackIno: source.ino.toString(10),
      sourceFormat: VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT,
      decoderRevision: VANILLA_DB_CACHE_DECODER_REVISION,
      schemaHash: sha1(await fs.readFile(getSchemaFilePath("wh3"))),
    });

    // A TS reader on the Rust-written file decodes the golden rows, and equals the Rust reader.
    const tsDump = dumpTsDb(cachePath);
    expect(tsDump.status).toBe("ready");
    expect(tsDump.tables?.[wdbcStoreInput.tablePath]?.typed).toEqual({ ok: wdbcStoreGolden.rows });
    expect(await dumpRustDb(cachePath)).toEqual(tsDump);

    // A repeat call is a hit: no progress.
    progress.length = 0;
    const again = await adapter.ensureNativeVanillaDbCache("wh3");
    await settle();
    expect(again.result.status).toBe("opened");
    expect(again.path).toBe(cachePath);
    expect(progress).toEqual([]);

    // The TS pipeline builds the same decoded content from the same identity (bytes may differ in gzip).
    const tsIdentity: VanillaDbCacheIdentity = { ...identity } as VanillaDbCacheIdentity;
    const pack = readPackIndex(dbPackPath, { game: "wh3" });
    const tsBuilt = await buildVanillaDbCacheExact(
      {
        game: "wh3",
        dbPackPath: identity.dbPackPath,
        pack,
        entries: selectVanillaDbTableEntries(pack),
        identity: tsIdentity,
      },
      {
        isCurrent: () => true,
        isSourceStillCurrent: () => true,
        loadSchema: (binding) => binding.NativeSchema.load(getSchemaFilePath("wh3")),
      },
    );
    expect(tsBuilt).toBeDefined();
    const tsFile = path.join(root, "ts-written.bin");
    await fs.writeFile(tsFile, tsBuilt!.bytes);
    const tsWritten = dumpTsDb(tsFile);
    expect(tsWritten.status).toBe("ready");
    expect({ ...tsWritten, summary: undefined }).toEqual({ ...tsDump, summary: undefined });
    expect(tsWritten.summary).toEqual(tsDump.summary);

    // A TS-written file at the cache path opens as current in Rust without a rebuild (new generation drops the
    // confirmed pair, so it is genuinely re-opened from disk).
    await (await import("../src/backend/main")).createMainCommands().vanillaCacheClose({ path: cachePath });
    await fs.copyFile(tsFile, `${cachePath}.swap`);
    await fs.rename(`${cachePath}.swap`, cachePath);
    const { vanillaCacheGeneration } = adapter;
    vanillaCacheGeneration.invalidate();
    progress.length = 0;
    const reopened = await adapter.ensureNativeVanillaDbCache("wh3");
    await settle();
    expect(reopened.result.status).toBe("opened");
    expect(progress).toEqual([]);
    expect(sha1(await fs.readFile(cachePath))).toBe(sha1(await fs.readFile(tsFile)));
    store.closeVanillaDbCacheReaders();
  });

  it("publishes over a file a TS reader holds open, and rebuilds when db.pack changes", async () => {
    const { userData, dbPackPath } = await setupDb();
    const adapter = await import("../src/vanillaCacheNative");
    const store = await import("../src/vanillaDbCache/store");
    const cachePath = path.join(userData, "vanilla-db-cache-wh3.bin");
    const first = await adapter.ensureNativeVanillaDbCache("wh3");
    expect(first.result.status).toBe("built");

    // addon-on `getVanillaDbCacheReader` opens the Rust-confirmed path.
    const held = await store.getVanillaDbCacheReader();
    expect(held).toBeDefined();
    const heldFd = openVanillaDbCache(createFileSource(cachePath))!;
    expect(heldFd.listTablePaths()).toEqual([wdbcStoreInput.tablePath]);

    // db.pack changed and the generation moved (a game switch): the next ensure rebuilds and publishes over it.
    await fs.utimes(dbPackPath, wdbcStoreInput.dbPackMtimeSeconds + 5, wdbcStoreInput.dbPackMtimeSeconds + 5);
    store.closeVanillaDbCacheReaders();
    const second = await adapter.ensureNativeVanillaDbCache("wh3");
    expect(second.result.status).toBe("built");
    expect(second.result.identity?.dbPackMtimeNs).not.toBe(first.result.identity?.dbPackMtimeNs);
    // The old handle still reads the old bytes; the new file is current.
    expect(heldFd.listTablePaths()).toEqual([wdbcStoreInput.tablePath]);
    heldFd.close();
    const fresh = await store.getVanillaDbCacheReader();
    expect(fresh?.meta.dbPackMtimeNs).toBe(second.result.identity?.dbPackMtimeNs);
    store.closeVanillaDbCacheReaders();
  });

  it("discards a corrupt file so the next ensure rebuilds it (the generation rules are tested in cargo)", async () => {
    const { userData } = await setupDb();
    const adapter = await import("../src/vanillaCacheNative");
    const store = await import("../src/vanillaDbCache/store");
    const cachePath = path.join(userData, "vanilla-db-cache-wh3.bin");
    const built = await adapter.ensureNativeVanillaDbCache("wh3");
    expect(built.path).toBe(cachePath);
    await store.discardVanillaDbCacheAfterNativeCorruption("test corruption");
    expect(fsSync.existsSync(cachePath)).toBe(false);
    const rebuilt = await adapter.ensureNativeVanillaDbCache("wh3");
    expect(rebuilt.result.status).toBe("built");
    store.closeVanillaDbCacheReaders();
  });

  it("answers no path for a game that is not the current one, or without a data folder", async () => {
    const { userData } = await setupDb();
    const adapter = await import("../src/vanillaCacheNative");
    // Another game: its folder is not known to the app, so there is nothing to build (the reader belongs to the current game).
    const other = await adapter.ensureNativeVanillaDbCache("wh2");
    expect(other.path).toBeUndefined();
    expect(other.result.status).toBe("unavailable");
    expect(fsSync.existsSync(path.join(userData, "vanilla-db-cache-wh2.bin"))).toBe(false);
  });
});

describe.skipIf(!addon)("Rust-owned WLCC through the adapter", () => {
  const writeLocPacks = async (dataFolder: string) => {
    await fs.mkdir(dataFolder, { recursive: true });
    await writeRawPack(
      path.join(dataFolder, "local_en.pack"),
      [
        {
          name: "text\\db\\b.loc",
          buffer: locTable([
            ["shared", "base"],
            ["base_only", "base value"],
            ["zeta", "z"],
          ]),
        },
        { name: "text\\db\\a.loc", buffer: locTable([["alpha", "a"]]) },
        { name: "db\\t_tables\\data__", buffer: Buffer.from("not a loc") },
      ],
      metadata,
    );
    await writeRawPack(
      path.join(dataFolder, "local_ge.pack"),
      [
        {
          name: "text\\db\\ge.loc",
          buffer: locTable([
            ["shared", "override"],
            ["ge_only", "g"],
          ]),
        },
      ],
      metadata,
    );
    return ["local_en.pack", "local_ge.pack"].map((name) => path.join(dataFolder, name));
  };

  it("Rust-built equals TS-built content, TS-written files open as current, and a tampered file rebuilds", async () => {
    root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-native-loc-"));
    const packPaths = await writeLocPacks(path.join(root, "data"));
    const tsUser = path.join(root, "ts-user");
    const rustUser = path.join(root, "rust-user");
    await fs.mkdir(tsUser);
    await fs.mkdir(rustUser);
    await bootRust(rustUser);
    const adapter = await import("../src/vanillaCacheNative");

    // TS store, TS identity and TS pack-set indexing (the old path), into its own userData.
    const gui = indexExactVanillaLocPackSet(packPaths, "wh3", "gui");
    const tsReader = await openOrBuildVanillaLocCache({
      userDataPath: tsUser,
      game: "wh3",
      packPaths,
      sourceFormat: EXACT_VANILLA_LOC_SOURCE_FORMAT,
      decoderRevision: EXACT_VANILLA_LOC_DECODER_REVISION,
      orderFingerprint: gui.orderFingerprint,
      packSet: gui,
    });
    expect(tsReader).toBeDefined();
    const tsBin = getVanillaLocCacheFilePath(tsUser, "wh3", packPaths);
    const tsDump = dumpTsLoc(tsBin);
    expect(tsDump.status).toBe("ready");

    // Rust builds the same set into its userData.
    const built = await adapter.ensureNativeVanillaLocCache({ game: "wh3", packPaths, order: "gui" });
    expect(built.status).toBe("built");
    const rustBin = getVanillaLocCacheFilePath(rustUser, "wh3", packPaths);
    expect(built.path).toBe(rustBin);
    expect(built.orderFingerprint).toBe(gui.orderFingerprint);
    expect(dumpTsLoc(rustBin)).toEqual(tsDump);
    expect(await dumpRustLoc(rustBin, {})).toEqual(dumpTsLoc(rustBin));
    expect(await fs.readFile(rustBin)).toEqual(await fs.readFile(tsBin));
    expect(await fs.readFile(`${rustBin}.id`, "utf8")).toEqual(await fs.readFile(`${tsBin}.id`, "utf8"));

    // The TS-written file, put where Rust looks, opens as current with no rewrite (its registry handle is closed first, so
    // the file is genuinely read again).
    await (await import("../src/backend/main")).createMainCommands().vanillaCacheClose({ path: rustBin });
    await fs.copyFile(tsBin, rustBin);
    await fs.copyFile(`${tsBin}.id`, `${rustBin}.id`);
    await fs.utimes(rustBin, 1_700_000_000, 1_700_000_000);
    const before = fsSync.statSync(rustBin).mtimeMs;
    const opened = await adapter.ensureNativeVanillaLocCache({ game: "wh3", packPaths, order: "gui" });
    expect(opened.status).toBe("opened");
    expect(opened.path).toBe(rustBin);
    expect(fsSync.statSync(rustBin).mtimeMs).toBe(before);

    // A tampered .bin is a miss: Rust rebuilds it (its registry handle is closed first, so the confirmed pair is not reused).
    await (await import("../src/backend/main")).createMainCommands().vanillaCacheClose({ path: rustBin });
    const original = await fs.readFile(rustBin);
    const tampered = Buffer.from(original);
    tampered[tampered.length - 1] ^= 0xff;
    await fs.writeFile(rustBin, tampered);
    const rebuilt = await adapter.ensureNativeVanillaLocCache({ game: "wh3", packPaths, order: "gui" });
    expect(rebuilt.status).toBe("built");
    expect(await fs.readFile(rustBin)).toEqual(original);
  });

  it("reports unreadable packs as an error the callers catch", async () => {
    root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-native-loc-"));
    await bootRust(root);
    const adapter = await import("../src/vanillaCacheNative");
    const bad = path.join(root, "local_en.pack");
    await fs.writeFile(bad, "not a pack");
    await expect(
      adapter.ensureNativeVanillaLocCache({ game: "wh3", packPaths: [bad], order: "gui" }),
    ).rejects.toThrow();
  });
});
