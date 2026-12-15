import { execFileSync } from "node:child_process";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { asWritable } from "./helpers/writableAppData";

type ModScanHook = (
  args: unknown,
  real: () => Promise<{ supported: boolean; records: Record<string, unknown>[] }>,
) => Promise<unknown>;
const scanMocks = vi.hoisted(() => ({
  steamRoot: "",
  modScan: undefined as ModScanHook | undefined,
  calls: [] as unknown[],
  results: [] as { supported: boolean }[],
  legacyFailures: new Set<string>(),
  onSteamLookup: undefined as (() => void | Promise<void>) | undefined,
}));

vi.mock("../src/backend/main", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../src/backend/main")>();
  return {
    ...actual,
    createMainCommands: () => {
      const commands = actual.createMainCommands();
      return {
        ...commands,
        modScan: async (args: Parameters<typeof commands.modScan>[0]) => {
          scanMocks.calls.push(args);
          const real = () => commands.modScan(args);
          const result = await (scanMocks.modScan ? scanMocks.modScan(args, real) : real());
          scanMocks.results.push(result as { supported: boolean });
          return result;
        },
      };
    },
  };
});

// Folder discovery is Rust and would find the Steam install of the machine running the test.
vi.mock("../src/appStateSync", () => ({ discoverGameFolders: async () => ({}) }));
vi.mock("../src/gamePathDiscovery", () => ({
  findSteamAppLocationForMain: async () => ({
    steamInstallPath: scanMocks.steamRoot,
    steamAppsFolder: scanMocks.steamRoot,
  }),
  getSteamInstallPathFromMain: async () => {
    await scanMocks.onSteamLookup?.();
    return scanMocks.steamRoot;
  },
  getLastUpdatedFromMain: async () => undefined,
}));
vi.mock("../src/steamPaths", () => ({ findSteamInstallPath: async () => scanMocks.steamRoot }));
vi.mock("../src/steamWorker", () => ({
  forkSteamWorker: () => {
    throw new Error("Steam worker must not be used by a scan");
  },
}));
vi.mock("../src/utility/legacyWorkshopPack", async () => {
  const nativeFs = await import("node:fs/promises");
  return {
    ensureLegacyWorkshopPack: vi.fn(async (folder: string, id: string) => {
      if (scanMocks.legacyFailures.has(id)) throw new Error(`synthetic legacy conversion failure for ${id}`);
      if (!(await nativeFs.readdir(folder)).some((name) => name.endsWith("_legacy.bin"))) return undefined;
      await nativeFs.writeFile(path.join(folder, `${id}.pack`), "legacy-pack-bytes");
      await nativeFs.utimes(path.join(folder, `${id}.pack`), 1_700_000_000.5, 1_700_000_000.5);
      return `${id}.pack`;
    }),
    isLegacyWorkshopBin: (name: string) => name.endsWith("_legacy.bin"),
    resolveLegacyPackName: async (id: string) => `${id}.pack`,
  };
});

type ScanModules = typeof import("../src/modFunctions") & { appData: typeof import("../src/appData").default };

let root = "";
let gameDir = "";
let dataDir = "";
let contentDir = "";
let steamDir = "";
let customDir = "";
let modFunctions: ScanModules;
let appData: typeof import("../src/appData").default;
const quiet = () => undefined;
const addonAvailable = async () => Boolean((await import("../src/native/loader")).getNativeBinding());
const subscriptionsVdf = (entries: Record<string, number>) =>
  `"subscribedfiles"\n{\n${Object.entries(entries)
    .map(([id, time]) => ` "${id}"\n {\n  "publishedfileid" "${id}"\n  "time_subscribed" "${time}"\n }\n`)
    .join("")}}`;
const writeSubscriptions = async (game: "wh3" | "rome2", entries: Record<string, number>) => {
  const { gameToSteamId } = await import("../src/supportedGames");
  await write(
    path.join(steamDir, "userdata", "76561198000000000", "ugc", `${gameToSteamId[game]}_subscriptions.vdf`),
    subscriptionsVdf(entries),
  );
};
/** Node's `utimes` cannot set times before 1970, so Windows PowerShell sets them (1.5 seconds before the epoch). */
const setTimeBefore1970 = (files: string[]) => {
  execFileSync(
    "powershell.exe",
    [
      "-NoProfile",
      "-NonInteractive",
      "-Command",
      "$env:WHMM_TEST_FILES -split '\\|' | ForEach-Object { [IO.File]::SetLastWriteTimeUtc($_, [datetime]::new(621355968000000000 - 15000000, 'Utc')) }",
    ],
    { env: { ...process.env, WHMM_TEST_FILES: files.join("|") } },
  );
};
const setTime = (file: string, seconds: number) => fs.utimes(file, seconds, seconds);

const write = async (file: string, contents = "pack") => {
  await fs.mkdir(path.dirname(file), { recursive: true });
  await fs.writeFile(file, contents);
  return file;
};

const directoryNames = async (folder: string) =>
  (await fs.readdir(folder, { withFileTypes: true })).filter((entry) => entry.isDirectory()).map((entry) => entry.name);
const packNames = async (folder: string) =>
  (await fs.readdir(folder, { withFileTypes: true }))
    .filter((entry) => entry.isFile() && entry.name.endsWith(".pack"))
    .map((entry) => entry.name);

beforeEach(async () => {
  root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-mod-scan-"));
  gameDir = path.join(root, "game");
  dataDir = path.join(gameDir, "data");
  contentDir = path.join(root, "workshop-content");
  steamDir = path.join(root, "steam");
  customDir = path.join(root, "custom");
  await Promise.all([fs.mkdir(dataDir, { recursive: true }), fs.mkdir(contentDir), fs.mkdir(steamDir)]);
  scanMocks.steamRoot = steamDir;

  const app = await import("../src/appData");
  const funcs = await import("../src/modFunctions");
  appData = app.default;
  modFunctions = { ...funcs, appData: appData } as ScanModules;
  asWritable(appData).currentGame = "wh3";
  appData.allVanillaPackNames = new Set();
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: gameDir,
    dataFolder: dataDir,
    contentFolder: contentDir,
    customModFolders: [{ id: "custom-source", path: customDir }],
    modSourceOrder: ["data", "workshop", "custom-source"],
  };
});

afterEach(async () => {
  if (root) await fs.rm(root, { recursive: true, force: true, maxRetries: 3 });
  root = "";
  scanMocks.steamRoot = "";
  scanMocks.modScan = undefined;
  scanMocks.calls = [];
  scanMocks.results = [];
  scanMocks.legacyFailures.clear();
  scanMocks.onSteamLookup = undefined;
  vi.restoreAllMocks();
  vi.resetModules();
});

describe("getMods TypeScript scan baseline", () => {
  it("keeps source groups and each directory's Node readdir order, including mixed-case and non-ASCII names", async () => {
    const moddingDir = path.join(dataDir, "modding");
    await fs.mkdir(moddingDir);
    await write(path.join(moddingDir, "z-mod.pack"));
    await write(path.join(moddingDir, "Ä-mod.pack"));
    await write(path.join(dataDir, "Z-data.pack"));
    await write(path.join(dataDir, "a-data.pack"));
    await write(path.join(dataDir, "upper.PACK"));
    await write(path.join(dataDir, "nested", "ignored.pack"));
    await write(path.join(dataDir, "manifest.txt"), "vanilla.pack\n");
    await write(path.join(dataDir, "vanilla.pack"));

    await write(path.join(contentDir, "100", "b.pack"));
    await write(path.join(contentDir, "100", "A.pack"));
    await write(path.join(contentDir, "invalid", "readme.txt"));
    await write(path.join(customDir, "root.pack"));
    await write(path.join(customDir, "one", "nested.pack"));
    await write(path.join(customDir, "whmm_backups", "backup.pack"));
    await write(path.join(customDir, "one", "deeper", "ignored.pack"));

    const expectedModding = await packNames(moddingDir);
    const expectedData = (await packNames(dataDir)).filter((name) => name !== "vanilla.pack");
    const expectedWorkshop = (
      await Promise.all(
        (await directoryNames(contentDir)).map(async (name) =>
          (await fs.readdir(path.join(contentDir, name))).some((file) => file.endsWith(".pack")) ? name : undefined,
        ),
      )
    ).filter((name): name is string => name !== undefined);
    const expectedContentPack = (await fs.readdir(path.join(contentDir, "100"))).find((name) => name.endsWith(".pack"));
    const expectedCustomRoot = (await packNames(customDir)).map((name) => path.join(customDir, name));
    const expectedCustomChildren = await (async () => {
      const dirs = (await fs.readdir(customDir, { withFileTypes: true }))
        .filter((entry) => entry.isDirectory() && entry.name !== "whmm_backups")
        .map((entry) => entry.name);
      return (
        await Promise.all(
          dirs.map(async (name) =>
            (await packNames(path.join(customDir, name))).map((pack) => path.join(customDir, name, pack)),
          ),
        )
      ).flat();
    })();

    const mods = await modFunctions.getMods(quiet);
    const names = mods.map((mod) => mod.name);
    expect(names.slice(0, expectedModding.length)).toEqual(expectedModding);
    expect(names.slice(expectedModding.length, expectedModding.length + expectedData.length)).toEqual(expectedData);
    expect(names[expectedModding.length + expectedData.length]).toBe(expectedContentPack);
    const workshopMods = mods.slice(
      expectedModding.length + expectedData.length,
      expectedModding.length + expectedData.length + expectedWorkshop.length,
    );
    expect(workshopMods.map((mod) => mod.workshopId)).toEqual(expectedWorkshop);
    expect(mods.slice(-expectedCustomRoot.length - expectedCustomChildren.length).map((mod) => mod.path)).toEqual([
      ...expectedCustomRoot,
      ...expectedCustomChildren,
    ]);
    expect(names).not.toContain("upper.PACK");
    expect(names).not.toContain("backup.pack");
    expect(names).not.toContain("ignored.pack");
    expect(mods.slice(0, expectedModding.length).every((mod) => mod.isInModding)).toBe(true);
    expect([...appData.allVanillaPackNames]).toEqual(["vanilla.pack"]);
  });

  it("preserves exact Node file times and the undefined/null serialization seam", async () => {
    await write(path.join(dataDir, "manifest.txt"), "vanilla.pack\n");
    const dataPack = await write(path.join(dataDir, "fractional.pack"));
    const contentPack = await write(path.join(contentDir, "42", "content.pack"));
    await fs.mkdir(path.join(steamDir, "userdata", "76561198000000000", "ugc"), { recursive: true });
    // The test uses an explicit subscription VDF for the current game's Steam app id.
    const { gameToSteamId } = await import("../src/supportedGames");
    await write(
      path.join(steamDir, "userdata", "76561198000000000", "ugc", `${gameToSteamId.wh3}_subscriptions.vdf`),
      '"subscribedfiles"\n{\n "appID" "1142710"\n "0"\n {\n  "publishedfileid" "42"\n  "time_subscribed" "123456789"\n }\n}',
    );
    await write(path.join(customDir, "nullable.pack"));
    await write(path.join(customDir, "nullable.json"), "null");

    const [dataStat, contentStat] = await Promise.all([fs.lstat(dataPack), fs.lstat(contentPack)]);
    const mods = await modFunctions.getMods(quiet);
    const data = mods.find((mod) => mod.name === "fractional.pack")!;
    const workshop = mods.find((mod) => mod.name === "content.pack")!;
    const custom = mods.find((mod) => mod.name === "nullable.pack")!;
    expect(data.lastChangedLocal).toBe(dataStat.mtimeMs);
    expect(data.size).toBe(dataStat.size);
    expect(workshop.lastChangedLocal).toBe(contentStat.mtimeMs);
    expect(workshop.size).toBe(contentStat.size);
    expect(workshop.subbedTime).toBe(123456789000);
    expect(Object.hasOwn(custom, "mergedModsData")).toBe(false);
    expect(Object.hasOwn(data, "loadOrder")).toBe(true);
    expect(Object.hasOwn(data, "subbedTime")).toBe(false);
    const serialized = JSON.parse(JSON.stringify(data));
    expect(Object.hasOwn(serialized, "loadOrder")).toBe(false);
    expect(Object.hasOwn(serialized, "lastChangedLocal")).toBe(true);
  });

  it("uses manifest first-token filtering, fallback vanilla names, and game-specific additions", async () => {
    const { gameToManifest } = await import("../src/supportedGames");
    await write(path.join(dataDir, "first.pack"));
    await write(path.join(dataDir, "second.pack"));
    await write(path.join(dataDir, "manifest.txt"), "first.pack ignored.pack\nnot-a-pack\n second.pack\textra.pack\n");
    await modFunctions.getMods(quiet);
    expect([...appData.allVanillaPackNames]).toEqual(["first.pack", "second.pack"]);

    await fs.rm(path.join(dataDir, "manifest.txt"));
    asWritable(appData).currentGame = "wh3";
    await modFunctions.getMods(quiet);
    expect([...appData.allVanillaPackNames]).toContain(gameToManifest.wh3![0]);

    asWritable(appData).currentGame = "rome2";
    appData.gamesToGameFolderPaths.rome2 = {
      ...appData.gamesToGameFolderPaths.wh3,
      gamePath: gameDir,
      dataFolder: dataDir,
      contentFolder: contentDir,
    };
    await modFunctions.getMods(quiet);
    expect([...appData.allVanillaPackNames]).toEqual(
      expect.arrayContaining(["gaul.pack", "blood_rome2.pack", "punic.pack"]),
    );

    asWritable(appData).currentGame = "attila";
    appData.gamesToGameFolderPaths.attila = {
      ...appData.gamesToGameFolderPaths.wh3,
      gamePath: gameDir,
      dataFolder: dataDir,
      contentFolder: contentDir,
    };
    await modFunctions.getMods(quiet);
    expect([...appData.allVanillaPackNames]).toContain("charlemagne.pack");
  });

  const lstatFailureFixture = async () => {
    const dataPackPath = await write(path.join(dataDir, "bad-stat.pack"));
    const contentPackPath = await write(path.join(contentDir, "bad-content-stat", "bad-content.pack"));
    const customPackPath = await write(path.join(customDir, "bad-custom-stat.pack"));
    await write(path.join(dataDir, "manifest.txt"), "");
    const contentDirectoryStat = await fs.stat(path.dirname(contentPackPath));
    const nativeFs = await import("node:fs");
    const originalLstat = nativeFs.promises.lstat.bind(nativeFs.promises);
    vi.spyOn(nativeFs.promises, "lstat").mockImplementation(async (file, ...args) => {
      if ([dataPackPath, contentPackPath, customPackPath].includes(String(file))) {
        throw Object.assign(new Error("synthetic lstat failure"), { code: "EACCES" });
      }
      return originalLstat(file, ...args);
    });
    return contentDirectoryStat;
  };
  const expectLstatFallbacks = (
    mods: Awaited<ReturnType<typeof modFunctions.getMods>>,
    logs: string[],
    birthtime: number,
  ) => {
    for (const name of ["bad-stat.pack", "bad-content.pack", "bad-custom-stat.pack"]) {
      const mod = mods.find((item) => item.name === name)!;
      expect(mod.lastChangedLocal).toBeUndefined();
      expect(mod.size).toBe(-1);
      expect(mod.isSymbolicLink).toBe(false);
    }
    expect(mods.find((item) => item.name === "bad-content.pack")?.subbedTime).toBe(birthtime);
    expect(logs.filter((message) => message.includes("synthetic lstat failure"))).toHaveLength(3);
  };

  it("logs a pack lstat failure and retains its fallback fields", async () => {
    const contentDirectoryStat = await lstatFailureFixture();
    const logs: string[] = [];
    const mods = await modFunctions.getModsFromTypeScript((message) => logs.push(message));
    expectLstatFallbacks(mods, logs, contentDirectoryStat.birthtimeMs);
  });

  it("logs a pack lstat failure and retains its fallback fields through getMods", async () => {
    const contentDirectoryStat = await lstatFailureFixture();
    if (await addonAvailable()) {
      // Rust does not call Node's lstat, so it reports the failed stat the way it would see it: a record that needs Node's.
      scanMocks.modScan = async (_args, real) => {
        const result = await real();
        for (const record of result.records) {
          if (["bad-stat.pack", "bad-content.pack", "bad-custom-stat.pack"].includes(record.name as string)) {
            Object.assign(record, { needsNodeStat: true, modifiedMs: null, size: null });
          }
        }
        return result;
      };
    }
    const logs: string[] = [];
    const mods = await modFunctions.getMods((message) => logs.push(message));
    expectLstatFallbacks(mods, logs, contentDirectoryStat.birthtimeMs);
    expect(scanMocks.results.length).toBe((await addonAvailable()) ? 1 : 0);
  });

  it("reports Windows file symlinks with the link's Node lstat metadata and skips them in custom folders", async (context) => {
    await write(path.join(dataDir, "manifest.txt"), "");
    const target = await write(path.join(root, "link-target.bin"), "outside-link-target");
    const dataLink = path.join(dataDir, "data-link.pack");
    const contentLink = path.join(contentDir, "symlink-item", "content-link.pack");
    const customLink = path.join(customDir, "custom-link.pack");
    await Promise.all([
      fs.mkdir(path.dirname(contentLink), { recursive: true }),
      fs.mkdir(customDir, { recursive: true }),
    ]);
    try {
      await Promise.all([
        fs.symlink(target, dataLink, "file"),
        fs.symlink(target, contentLink, "file"),
        fs.symlink(target, customLink, "file"),
      ]);
    } catch (error) {
      context.skip(`file symlink creation unavailable in this environment: ${String(error)}`);
    }
    const [dataLinkStat, contentLinkStat] = await Promise.all([fs.lstat(dataLink), fs.lstat(contentLink)]);
    const mods = await modFunctions.getMods(quiet);
    const data = mods.find((mod) => mod.name === "data-link.pack")!;
    const content = mods.find((mod) => mod.name === "content-link.pack")!;
    expect(data.isSymbolicLink).toBe(true);
    expect(data.size).toBe(dataLinkStat.size);
    expect(content.isSymbolicLink).toBe(true);
    expect(content.size).toBe(contentLinkStat.size);
    expect(mods.some((mod) => mod.name === "custom-link.pack")).toBe(false);
  });

  it("pins how the Windows scanner treats junction entries using Node Dirent classification", async (context) => {
    const target = path.join(root, "junction-target");
    const contentJunction = path.join(contentDir, "junction-item");
    const customJunction = path.join(customDir, "junction-child");
    await write(path.join(target, "inside.pack"));
    await fs.mkdir(customDir, { recursive: true });
    try {
      await Promise.all([
        fs.symlink(target, contentJunction, "junction"),
        fs.symlink(target, customJunction, "junction"),
      ]);
    } catch (error) {
      context.skip(`junction creation unavailable in this environment: ${String(error)}`);
    }
    const [contentEntry, customEntry] = await Promise.all([
      fs
        .readdir(contentDir, { withFileTypes: true })
        .then((entries) => entries.find((entry) => entry.name === "junction-item")!),
      fs
        .readdir(customDir, { withFileTypes: true })
        .then((entries) => entries.find((entry) => entry.name === "junction-child")!),
    ]);
    const mods = await modFunctions.getMods(quiet);
    expect(mods.some((mod) => mod.path === path.join(contentJunction, "inside.pack"))).toBe(contentEntry.isDirectory());
    expect(mods.some((mod) => mod.path === path.join(customJunction, "inside.pack"))).toBe(customEntry.isDirectory());
  });

  it("ignores .json files beside packs and does not list or create <game>\\merged", async () => {
    await write(path.join(dataDir, "manifest.txt"), "");
    await write(path.join(dataDir, "foo.pack"));
    await write(path.join(dataDir, "foo.json"), '{"not":"an array"}');
    await write(path.join(dataDir, "bar.pack"));
    await write(path.join(dataDir, "bar.json"), '[{"path":"x","name":"x.pack"}]');
    await write(path.join(customDir, "baz.pack"));
    await write(path.join(customDir, "baz.json"), "[1,2]");
    const mergedDir = path.join(gameDir, "merged");
    await write(path.join(mergedDir, "old-merged.pack"));
    await write(path.join(mergedDir, "old-merged.json"), "[]");
    const mods = await modFunctions.getMods(quiet);
    for (const name of ["foo.pack", "bar.pack", "baz.pack"]) {
      const mod = mods.find((iterMod) => iterMod.name === name)!;
      expect(mod).toBeDefined();
      expect(Object.hasOwn(mod, "mergedModsData")).toBe(false);
    }
    expect(mods.some((mod) => mod.name === "old-merged.pack")).toBe(false);
    await fs.rm(mergedDir, { recursive: true, force: true });
    await modFunctions.getMods(quiet);
    await expect(fs.stat(mergedDir)).rejects.toThrow();
  });

  it("selects PNG before JPG for data and workshop, and the named companion for custom mods", async () => {
    await write(path.join(dataDir, "manifest.txt"), "");
    await write(path.join(dataDir, "thumb.pack"));
    await write(path.join(dataDir, "thumb.jpg"));
    await write(path.join(dataDir, "thumb.png"));
    await write(path.join(contentDir, "9", "workshop.pack"));
    await write(path.join(contentDir, "9", "z.jpg"));
    await write(path.join(contentDir, "9", "a.png"));
    await write(path.join(customDir, "named.pack"));
    await write(path.join(customDir, "named.jpg"));
    await write(path.join(customDir, "named.png"));
    const mods = await modFunctions.getMods(quiet);
    expect(mods.find((mod) => mod.name === "thumb.pack")?.imgPath).toBe(path.join(dataDir, "thumb.png"));
    expect(mods.find((mod) => mod.name === "workshop.pack")?.imgPath).toBe(path.join(contentDir, "9", "a.png"));
    expect(mods.find((mod) => mod.name === "named.pack")?.imgPath).toBe(path.join(customDir, "named.png"));
  });

  it("invokes legacy conversion only for folders without a pack, without Steam or network access", async () => {
    const { ensureLegacyWorkshopPack } = await import("../src/utility/legacyWorkshopPack");
    vi.mocked(ensureLegacyWorkshopPack).mockClear();
    await write(path.join(contentDir, "77", "123_legacy.bin"), "legacy bytes");
    await write(path.join(contentDir, "78", "existing.pack"));
    const mods = await modFunctions.getMods(quiet);
    expect(ensureLegacyWorkshopPack).toHaveBeenCalledTimes(1);
    expect(mods.some((mod) => mod.workshopId === "77" && mod.name === "77.pack")).toBe(true);
    expect(await fs.readFile(path.join(contentDir, "77", "77.pack"), "utf8")).toBe("legacy-pack-bytes");
  });

  const parityFixture = async () => {
    const customTwo = path.join(root, "custom-two");
    const moddingDir = path.join(dataDir, "modding");
    appData.gamesToGameFolderPaths.wh3.customModFolders = [
      { id: "dup", path: customDir },
      { id: "dup", path: customTwo },
      { id: "absent", path: path.join(root, "absent") },
    ];
    await write(path.join(dataDir, "manifest.txt"), "vanilla.pack\n\ufeffbase.pack ignored.pack\n");
    await Promise.all(["vanilla.pack", "base.pack"].map((name) => write(path.join(dataDir, name))));
    await Promise.all([
      write(path.join(moddingDir, "m-one.pack")),
      write(path.join(moddingDir, "M-two.pack")),
      write(path.join(moddingDir, "m-thumb.pack")),
      write(path.join(moddingDir, "m-thumb.png")),
      write(path.join(dataDir, "d-frac.pack")),
      write(path.join(dataDir, "d-post2038.pack")),
      write(path.join(dataDir, "d-pre1970.pack")),
      write(path.join(dataDir, "d-thumb.pack")),
      write(path.join(dataDir, "d-thumb.jpg")),
      write(path.join(dataDir, "d-json.pack")),
      write(path.join(dataDir, "d-json.json"), '{"merged":["a","b"]}'),
      write(path.join(dataDir, "d-badjson.pack")),
      write(path.join(dataDir, "d-badjson.json"), "{"),
      write(path.join(dataDir, "shared.pack")),
      write(path.join(dataDir, "upper.PACK")),
      write(path.join(dataDir, "nested", "ignored.pack")),
      write(path.join(contentDir, "500", "shared.pack")),
      write(path.join(contentDir, "500", "pic.png")),
      write(path.join(contentDir, "100", "b.pack")),
      write(path.join(contentDir, "100", "A.pack")),
      write(path.join(contentDir, "100", "z.jpg")),
      write(path.join(contentDir, "100", "a.png")),
      write(path.join(contentDir, "101", "readme.txt")),
      write(path.join(contentDir, "102", "legacy_legacy.bin")),
      write(path.join(contentDir, "105", "subscribed.pack")),
      write(path.join(contentDir, "105", "only.jpg")),
      write(path.join(contentDir, "106", "post2038.pack")),
      write(path.join(contentDir, "107", "x.png")),
      write(path.join(contentDir, "107", "x.pack")),
      write(path.join(contentDir, "loose-file.pack")),
      write(path.join(customDir, "root.pack")),
      write(path.join(customDir, "root.png")),
      write(path.join(customDir, "pre1970.pack")),
      write(path.join(customDir, "frac.pack")),
      write(path.join(customDir, "child-one", "nested.pack")),
      write(path.join(customDir, "child-one", "other.jpg")),
      write(path.join(customDir, "child-one", "nested.json"), "[1,2]"),
      write(path.join(customDir, "child-two", "UPPER.PACK")),
      write(path.join(customDir, "whmm_backups", "backup.pack")),
      write(path.join(customDir, "child-one", "deeper", "ignored.pack")),
      write(path.join(customTwo, "root.pack")),
      write(path.join(customTwo, "second.pack")),
    ]);
    await fs.mkdir(path.join(dataDir, "dir.pack"));
    await fs.mkdir(path.join(contentDir, "103", "x.pack"), { recursive: true });
    await Promise.all([
      setTime(path.join(dataDir, "d-frac.pack"), 1_700_000_000.123456),
      setTime(path.join(dataDir, "d-post2038.pack"), 2_147_483_648.5),
      setTime(path.join(contentDir, "106", "post2038.pack"), 2_147_483_649.25),
      setTime(path.join(customDir, "frac.pack"), 1_234_567_890.987654),
    ]);
    if (process.platform === "win32") {
      setTimeBefore1970([path.join(dataDir, "d-pre1970.pack"), path.join(customDir, "pre1970.pack")]);
    }
    await writeSubscriptions("wh3", { "100": 111, "105": 222 });
  };

  const readdirCalls: string[] = [];
  const readdirSpy = async () => {
    const nativeFs = await import("node:fs");
    const calls = readdirCalls;
    calls.length = 0;
    if (vi.isMockFunction(nativeFs.promises.readdir)) return calls;
    const original = nativeFs.promises.readdir.bind(nativeFs.promises);
    vi.spyOn(nativeFs.promises, "readdir").mockImplementation(((target: string, ...rest: unknown[]) => {
      calls.push(String(target));
      return (original as (...args: unknown[]) => unknown)(target, ...rest);
    }) as unknown as typeof nativeFs.promises.readdir);
    return calls;
  };

  /** Runs `getMods` and the TypeScript scanner on the same files and returns both sides. */
  const scanBoth = async (afterFirstScan?: () => Promise<void>) => {
    const readdirs = await readdirSpy();
    const nativeLogs: string[] = [];
    const tsLogs: string[] = [];
    appData.allVanillaPackNames = new Set();
    const native = await modFunctions.getMods((message) => nativeLogs.push(message));
    const nativeVanilla = [...appData.allVanillaPackNames];
    const nativeReaddirs = readdirs.splice(0);
    await afterFirstScan?.();
    appData.allVanillaPackNames = new Set();
    const typeScript = await modFunctions.getModsFromTypeScript((message) => tsLogs.push(message));
    const tsVanilla = [...appData.allVanillaPackNames];
    const tsReaddirs = readdirs.splice(0);
    return { native, typeScript, nativeVanilla, tsVanilla, nativeLogs, tsLogs, nativeReaddirs, tsReaddirs };
  };

  const expectNativeResultWasUsed = (nativeReaddirs: string[], tsReaddirs: string[]) => {
    expect(scanMocks.calls).toHaveLength(1);
    expect(scanMocks.results).toHaveLength(1);
    expect(scanMocks.results[0].supported).toBe(true);
    const roots = [dataDir, path.join(dataDir, "modding"), contentDir];
    for (const folder of roots) expect(nativeReaddirs).not.toContain(folder);
    for (const folder of [dataDir, contentDir]) expect(tsReaddirs).toContain(folder);
  };

  const expectSameScan = (both: Awaited<ReturnType<typeof scanBoth>>) => {
    expect(both.native).toStrictEqual(both.typeScript);
    expect(both.native.map((mod) => Object.keys(mod))).toStrictEqual(both.typeScript.map((mod) => Object.keys(mod)));
    expect(both.nativeVanilla).toStrictEqual(both.tsVanilla);
    expect([...both.nativeLogs].sort()).toStrictEqual([...both.tsLogs].sort());
  };

  it("gives getMods and the TypeScript scanner the same mods for every source, name and time", async (context) => {
    if (!(await addonAvailable())) context.skip("native addon unavailable: getMods is the TypeScript scanner");
    const errors = vi.spyOn(console, "error").mockImplementation(quiet);
    vi.spyOn(console, "log").mockImplementation(quiet);
    await parityFixture();
    for (const withManifest of [true, false]) {
      if (!withManifest) await fs.rm(path.join(dataDir, "manifest.txt"));
      scanMocks.calls = [];
      scanMocks.results = [];
      const both = await scanBoth(() => fs.rm(path.join(contentDir, "102", "102.pack"), { force: true }));
      expectNativeResultWasUsed(both.nativeReaddirs, both.tsReaddirs);
      expectSameScan(both);
      const names = both.native.map((mod) => mod.name);
      expect(names).toEqual(
        expect.arrayContaining(["m-one.pack", "d-pre1970.pack", "x.pack", "102.pack", "second.pack"]),
      );
      expect(both.native.filter((mod) => mod.sourceId === "dup")).toHaveLength(6);
      expect(both.native.find((mod) => mod.name === "shared.pack" && mod.isInData)?.imgPath).toBe(
        path.join(contentDir, "500", "pic.png"),
      );
      expect(both.native.find((mod) => mod.name === "d-pre1970.pack")?.lastChangedLocal).toBe(
        (await fs.lstat(path.join(dataDir, "d-pre1970.pack"))).mtimeMs,
      );
      expect(both.native.some((mod) => mod.name === "dir.pack")).toBe(false);
      expect(both.nativeVanilla).toEqual(
        withManifest ? ["vanilla.pack", "base.pack"] : expect.arrayContaining(["data.pack"]),
      );
    }
    expect(errors).not.toHaveBeenCalled();
  });

  it("gives getMods and the TypeScript scanner the same mods for junctions", async (context) => {
    if (!(await addonAvailable())) context.skip("native addon unavailable: getMods is the TypeScript scanner");
    vi.spyOn(console, "log").mockImplementation(quiet);
    const target = path.join(root, "junction-target");
    await write(path.join(target, "inside.pack"));
    await write(path.join(dataDir, "manifest.txt"), "");
    await write(path.join(contentDir, "9", "plain.pack"));
    await fs.mkdir(customDir, { recursive: true });
    await fs.symlink(target, path.join(dataDir, "junction-mod.pack"), "junction");
    await fs.symlink(target, path.join(contentDir, "junction-folder"), "junction");
    await fs.symlink(target, path.join(contentDir, "9", "junction-pack.pack"), "junction");
    await fs.symlink(target, path.join(customDir, "junction-child"), "junction");
    const both = await scanBoth();
    expectNativeResultWasUsed(both.nativeReaddirs, both.tsReaddirs);
    expectSameScan(both);
    expect(both.native.find((mod) => mod.name === "junction-mod.pack")?.isSymbolicLink).toBe(true);
    expect(both.native.some((mod) => mod.workshopId === "junction-folder")).toBe(false);
  });

  it("gives getMods and the TypeScript scanner the same mods for file symlinks", async (context) => {
    if (!(await addonAvailable())) context.skip("native addon unavailable: getMods is the TypeScript scanner");
    vi.spyOn(console, "log").mockImplementation(quiet);
    const target = await write(path.join(root, "link-target.bin"), "outside-link-target");
    await write(path.join(dataDir, "manifest.txt"), "");
    await fs.mkdir(path.join(contentDir, "9"), { recursive: true });
    await fs.mkdir(customDir, { recursive: true });
    try {
      await fs.symlink(target, path.join(dataDir, "data-link.pack"), "file");
      await fs.symlink(target, path.join(contentDir, "9", "content-link.pack"), "file");
      await fs.symlink(target, path.join(customDir, "custom-link.pack"), "file");
    } catch (error) {
      context.skip(`file symlink creation unavailable in this environment: ${String(error)}`);
    }
    const both = await scanBoth();
    expectNativeResultWasUsed(both.nativeReaddirs, both.tsReaddirs);
    expectSameScan(both);
    expect(both.native.find((mod) => mod.name === "data-link.pack")?.isSymbolicLink).toBe(true);
    expect(both.native.find((mod) => mod.name === "content-link.pack")?.isSymbolicLink).toBe(true);
  });

  /** Windows reparse points whose tag is not a name surrogate (the kind a cloud placeholder has), made with FSCTL_SET_REPARSE_POINT. */
  const setReparseTag = async (targets: string[]) => {
    const script = path.join(root, "set-reparse-tag.ps1");
    await fs.writeFile(
      script,
      [
        "Add-Type -TypeDefinition @'",
        "using System; using System.Runtime.InteropServices; using Microsoft.Win32.SafeHandles;",
        "public static class ReparseTag {",
        '  [DllImport("kernel32.dll", SetLastError=true, CharSet=CharSet.Unicode)] static extern SafeFileHandle CreateFileW(string n, uint a, uint s, IntPtr sa, uint d, uint f, IntPtr t);',
        '  [DllImport("kernel32.dll", SetLastError=true)] static extern bool DeviceIoControl(SafeFileHandle h, uint c, byte[] i, uint il, IntPtr o, uint ol, out uint r, IntPtr ov);',
        "  public static int Set(string path) {",
        "    var h = CreateFileW(path, 0x40000000, 0, IntPtr.Zero, 3, 0x02200000, IntPtr.Zero);",
        "    if (h.IsInvalid) return Marshal.GetLastWin32Error();",
        "    var buffer = new byte[8]; BitConverter.GetBytes(0x80001234u).CopyTo(buffer, 0);",
        "    uint returned; bool ok = DeviceIoControl(h, 0x900A4, buffer, 8, IntPtr.Zero, 0, out returned, IntPtr.Zero);",
        "    int error = ok ? 0 : Marshal.GetLastWin32Error(); h.Dispose(); return error;",
        "  }",
        "}",
        "'@",
        "foreach ($p in ($env:WHMM_TEST_FILES -split '\\|')) { $r = [ReparseTag]::Set($p); if ($r -ne 0) { throw \"reparse tag failed ($r) for $p\" } }",
      ].join("\n"),
    );
    execFileSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", script], {
      env: { ...process.env, WHMM_TEST_FILES: targets.join("|") },
    });
  };

  it("gives getMods and the TypeScript scanner the same mods for reparse points without a name-surrogate tag", async (context) => {
    if (!(await addonAvailable())) context.skip("native addon unavailable: getMods is the TypeScript scanner");
    if (process.platform !== "win32") context.skip("reparse points are Windows only");
    vi.spyOn(console, "log").mockImplementation(quiet);
    await write(path.join(dataDir, "manifest.txt"), "");
    const tagged = [
      await write(path.join(dataDir, "rp-data.pack")),
      await write(path.join(contentDir, "9", "rp-workshop.pack")),
      await write(path.join(customDir, "rp-custom.pack")),
      await write(path.join(customDir, "child", "rp-child.pack")),
      path.join(contentDir, "rp-folder"),
    ];
    await write(path.join(dataDir, "plain.pack"));
    await write(path.join(contentDir, "8", "plain.pack"));
    await write(path.join(customDir, "plain.pack"));
    await fs.mkdir(tagged[4]);
    try {
      await setReparseTag(tagged);
      const both = await scanBoth();
      expectNativeResultWasUsed(both.nativeReaddirs, both.tsReaddirs);
      expectSameScan(both);
      const names = both.native.map((mod) => mod.name);
      expect(names).toEqual(expect.arrayContaining(["rp-data.pack", "rp-workshop.pack", "plain.pack"]));
      expect(names).not.toContain("rp-custom.pack");
      expect(names).not.toContain("rp-child.pack");
      expect(both.native.some((mod) => mod.workshopId === "rp-folder")).toBe(false);
    } finally {
      await Promise.all(
        tagged.map((target) => fs.rm(target, { force: true }).catch(() => fs.rmdir(target).catch(quiet))),
      );
    }
  });

  const simpleFixture = async () => {
    await write(path.join(dataDir, "manifest.txt"), "vanilla.pack\n");
    await write(path.join(dataDir, "data-mod.pack"));
    await write(path.join(contentDir, "70", "workshop.pack"));
    await write(path.join(customDir, "child", "custom.pack"));
  };

  it("falls back to the TypeScript scan with a logged error when the command fails", async (context) => {
    if (!(await addonAvailable())) context.skip("native addon unavailable");
    const errors = vi.spyOn(console, "error").mockImplementation(quiet);
    vi.spyOn(console, "log").mockImplementation(quiet);
    await simpleFixture();
    const failure = new Error("synthetic native failure");
    scanMocks.modScan = async () => {
      throw failure;
    };
    const both = await scanBoth();
    expect(both.native).toStrictEqual(both.typeScript);
    expect(both.nativeVanilla).toStrictEqual(both.tsVanilla);
    expect(both.nativeReaddirs).toContain(dataDir);
    expect(errors).toHaveBeenCalledTimes(1);
    expect(String(errors.mock.calls[0][0])).toContain("Native mod scan failed");
    expect(errors.mock.calls[0][1]).toBe(failure);
  });

  it("falls back to the TypeScript scan with a logged error when the result is unsupported", async (context) => {
    if (!(await addonAvailable())) context.skip("native addon unavailable");
    const errors = vi.spyOn(console, "error").mockImplementation(quiet);
    vi.spyOn(console, "log").mockImplementation(quiet);
    await simpleFixture();
    scanMocks.modScan = async (_args, real) => ({
      ...(await real()),
      supported: false,
      records: [],
      vanillaPackNames: [],
    });
    const both = await scanBoth();
    expect(both.native).toStrictEqual(both.typeScript);
    expect(both.nativeVanilla).toStrictEqual(both.tsVanilla);
    expect(both.nativeReaddirs).toContain(dataDir);
    expect(errors).toHaveBeenCalledTimes(1);
    expect(String(errors.mock.calls[0][0])).toContain("cannot represent");
  });

  it("rejects like the TypeScript scan when a folder cannot be listed, after logging the native error", async (context) => {
    if (!(await addonAvailable())) context.skip("native addon unavailable");
    const errors = vi.spyOn(console, "error").mockImplementation(quiet);
    vi.spyOn(console, "log").mockImplementation(quiet);
    await simpleFixture();
    await fs.rm(contentDir, { recursive: true });
    const typeScriptError = await modFunctions.getModsFromTypeScript(quiet).catch((error: Error) => error);
    expect(typeScriptError).toBeInstanceOf(Error);
    const nativeError = await modFunctions.getMods(quiet).catch((error: Error) => error);
    expect((nativeError as Error).message).toBe((typeScriptError as Error).message);
    expect(errors).toHaveBeenCalledTimes(1);
    expect(String(errors.mock.calls[0][0])).toContain("Native mod scan failed");
  });

  it("runs the TypeScript scan without logging or a native call when the addon is missing", async (context) => {
    if (await addonAvailable()) context.skip("native addon available");
    const errors = vi.spyOn(console, "error").mockImplementation(quiet);
    vi.spyOn(console, "log").mockImplementation(quiet);
    await simpleFixture();
    const both = await scanBoth();
    expect(both.native).toStrictEqual(both.typeScript);
    expect(scanMocks.calls).toHaveLength(0);
    expect(errors).not.toHaveBeenCalled();
  });

  it("drops only a mod that fails to build, without rescanning", async (context) => {
    if (!(await addonAvailable())) context.skip("native addon unavailable");
    const errors = vi.spyOn(console, "error").mockImplementation(quiet);
    vi.spyOn(console, "log").mockImplementation(quiet);
    await simpleFixture();
    await write(path.join(contentDir, "88", "88_legacy.bin"));
    await write(path.join(contentDir, "99", "last.pack"));
    scanMocks.legacyFailures.add("88");
    const readdirs = await readdirSpy();
    const mods = await modFunctions.getMods(quiet);
    expect(mods.map((mod) => mod.name).filter((name) => name !== "data-mod.pack")).toEqual(
      expect.arrayContaining(["workshop.pack", "last.pack", "custom.pack"]),
    );
    expect(mods.some((mod) => mod.workshopId === "88")).toBe(false);
    expect(scanMocks.calls).toHaveLength(1);
    expect(readdirs).not.toContain(dataDir);
    expect(readdirs).not.toContain(contentDir);
    expect(errors).not.toHaveBeenCalled();
  });

  it("keeps Node's logs for Workshop folders that take the normal path", async (context) => {
    if (!(await addonAvailable())) context.skip("native addon unavailable");
    vi.spyOn(console, "log").mockImplementation(quiet);
    await simpleFixture();
    await write(path.join(contentDir, "77", "77_legacy.bin"));
    const nativeFs = await import("node:fs");
    const originalStat = nativeFs.promises.stat.bind(nativeFs.promises);
    vi.spyOn(nativeFs.promises, "stat").mockImplementation((async (file: string, ...args: unknown[]) => {
      if (String(file) === path.join(contentDir, "77")) {
        throw Object.assign(new Error("synthetic stat failure"), { code: "EACCES" });
      }
      return (originalStat as (...rest: unknown[]) => unknown)(file, ...args);
    }) as unknown as typeof nativeFs.promises.stat);
    const both = await scanBoth(() => fs.rm(path.join(contentDir, "77", "77.pack")));
    expectNativeResultWasUsed(both.nativeReaddirs, both.tsReaddirs);
    expectSameScan(both);
    expect(both.nativeLogs.filter((message) => message.includes("synthetic stat failure"))).toHaveLength(1);
    expect(both.native.some((mod) => mod.workshopId === "77")).toBe(true);
  });

  it("builds every mod from the game the scan started with when the game changes during the command", async (context) => {
    if (!(await addonAvailable())) context.skip("native addon unavailable");
    vi.spyOn(console, "log").mockImplementation(quiet);
    const otherRoot = path.join(root, "other-game");
    const other = {
      gamePath: path.join(otherRoot, "game"),
      dataFolder: path.join(otherRoot, "game", "data"),
      contentFolder: path.join(otherRoot, "content"),
      customModFolders: [{ id: "other-source", path: path.join(otherRoot, "custom") }],
      modSourceOrder: ["data", "workshop", "other-source"],
    };
    await write(path.join(dataDir, "manifest.txt"), "");
    await write(path.join(dataDir, "with-thumb.pack"));
    await write(path.join(dataDir, "with-thumb.png"));
    await write(path.join(dataDir, "other-thumb.pack"));
    await write(path.join(other.dataFolder, "other-thumb.png"));
    await write(path.join(contentDir, "70", "workshop.pack"));
    await write(path.join(contentDir, "77", "77_legacy.bin"));
    await write(path.join(other.contentFolder, "70", "other-workshop.pack"));
    await write(path.join(other.contentFolder, "77", "other-legacy.pack"));
    await write(path.join(customDir, "custom.pack"));
    await write(path.join(other.customModFolders[0].path, "other-custom.pack"));
    await writeSubscriptions("wh3", {});
    scanMocks.modScan = async (_args, real) => {
      const result = await real();
      asWritable(appData).currentGame = "rome2";
      appData.gamesToGameFolderPaths.rome2 = other;
      await writeSubscriptions("wh3", { "77": 111 });
      await writeSubscriptions("rome2", { "77": 222 });
      return result;
    };
    const mods = await modFunctions.getMods(quiet);
    expect(scanMocks.calls).toHaveLength(1);
    expect(appData.currentGame).toBe("rome2");
    expect(mods.map((mod) => mod.name).sort()).toEqual(
      ["77.pack", "custom.pack", "other-thumb.pack", "with-thumb.pack", "workshop.pack"].sort(),
    );
    for (const mod of mods) {
      expect(mod.path.startsWith(otherRoot)).toBe(false);
      expect(mod.modDirectory.startsWith(otherRoot)).toBe(false);
      expect(mod.imgPath.startsWith(otherRoot)).toBe(false);
    }
    expect(mods.find((mod) => mod.name === "with-thumb.pack")?.imgPath).toBe(path.join(dataDir, "with-thumb.png"));
    expect(mods.find((mod) => mod.name === "other-thumb.pack")?.imgPath).toBe("");
    expect(mods.find((mod) => mod.name === "77.pack")?.subbedTime).toBe(111_000);
    expect(mods.find((mod) => mod.name === "77.pack")?.path).toBe(path.join(contentDir, "77", "77.pack"));
  });

  /** wh3 is current; rome2 has its own manifest, data folder and vanilla pack. Returns the switch to rome2. */
  const twoGameFixture = async () => {
    const rome = path.join(root, "rome-game");
    const romeData = path.join(rome, "data");
    await write(path.join(dataDir, "manifest.txt"), "wh3-vanilla.pack\n");
    await write(path.join(dataDir, "wh3-vanilla.pack"));
    await write(path.join(dataDir, "wh3-mod.pack"));
    await write(path.join(romeData, "manifest.txt"), "rome-vanilla.pack\n");
    await write(path.join(romeData, "rome-vanilla.pack"));
    await write(path.join(romeData, "rome-mod.pack"));
    return () => {
      asWritable(appData).currentGame = "rome2";
      appData.gamesToGameFolderPaths.rome2 = {
        gamePath: rome,
        dataFolder: romeData,
        contentFolder: path.join(root, "rome-content"),
        customModFolders: [],
        modSourceOrder: ["data", "workshop"],
      };
    };
  };
  const expectOriginalGameDataOnly = (mods: Awaited<ReturnType<typeof modFunctions.getMods>>) => {
    expect(mods.filter((mod) => mod.isInData).map((mod) => mod.name)).toEqual(["wh3-mod.pack"]);
    expect(mods.some((mod) => mod.path.startsWith(path.join(root, "rome-game")))).toBe(false);
    // The scan's game is no longer current, so it publishes no names.
    expect([...appData.allVanillaPackNames]).toEqual([]);
  };

  it("filters the data folder of the game the TypeScript scan started with, with that game's manifest, after a switch during the subscription lookup", async () => {
    vi.spyOn(console, "log").mockImplementation(quiet);
    const switchGame = await twoGameFixture();
    scanMocks.onSteamLookup = switchGame;
    expectOriginalGameDataOnly(await modFunctions.getModsFromTypeScript(quiet));
  });

  it("filters the data folder of the game the scan started with, with that game's manifest, when a command error follows a game switch", async (context) => {
    if (!(await addonAvailable())) context.skip("native addon unavailable");
    vi.spyOn(console, "error").mockImplementation(quiet);
    vi.spyOn(console, "log").mockImplementation(quiet);
    const switchGame = await twoGameFixture();
    scanMocks.modScan = async () => {
      switchGame();
      throw new Error("synthetic native failure");
    };
    expectOriginalGameDataOnly(await modFunctions.getMods(quiet));
  });

  it("builds the Workshop mods of the game the TypeScript scan started with after a switch during the subscription lookup", async () => {
    vi.spyOn(console, "log").mockImplementation(quiet);
    const switchGame = await twoGameFixture();
    await write(path.join(contentDir, "70", "workshop.pack"));
    scanMocks.onSteamLookup = switchGame;
    const mods = await modFunctions.getModsFromTypeScript(quiet);
    expect(mods.map((mod) => mod.name).sort()).toEqual(["wh3-mod.pack", "workshop.pack"]);
    expect(mods.find((mod) => mod.name === "workshop.pack")?.path).toBe(path.join(contentDir, "70", "workshop.pack"));
  });

  it("uses the saved game for the subscription fallback of the TypeScript scan after a switch during the first lookup", async () => {
    vi.spyOn(console, "log").mockImplementation(quiet);
    const switchGame = await twoGameFixture();
    await write(path.join(contentDir, "70", "workshop.pack"));
    await writeSubscriptions("wh3", {});
    let lookups = 0;
    scanMocks.onSteamLookup = async () => {
      // The first lookup is the scan's own. The Workshop id is missing from its result, so a later lookup is the
      // fallback, which starts after the switch and reads each game's own, different time.
      if (++lookups === 1) return switchGame();
      if (lookups !== 2) return;
      await writeSubscriptions("wh3", { "70": 111 });
      await writeSubscriptions("rome2", { "70": 222 });
    };
    const mods = await modFunctions.getModsFromTypeScript(quiet);
    expect(lookups).toBeGreaterThan(1);
    expect(mods.find((mod) => mod.name === "workshop.pack")?.subbedTime).toBe(111_000);
  });

  describe("vanilla pack names", () => {
    const runs: [string, () => Promise<unknown>, boolean][] = [
      ["the TypeScript scan", () => modFunctions.getModsFromTypeScript(quiet), false],
      ["getMods", () => modFunctions.getMods(quiet), false],
      [
        "getMods falling back to the TypeScript scan",
        () => {
          scanMocks.modScan = async () => {
            throw new Error("synthetic native failure");
          };
          return modFunctions.getMods(quiet);
        },
        true,
      ],
    ];
    /** Stops the first subscription lookup, which is the older scan's, until released. */
    const holdFirstLookup = () => {
      let release!: () => void;
      let reach!: () => void;
      const gate = new Promise<void>((resolve) => (release = resolve));
      const reached = new Promise<void>((resolve) => (reach = resolve));
      let first = true;
      scanMocks.onSteamLookup = () => {
        if (!first) return;
        first = false;
        reach();
        return gate;
      };
      return { reached, release };
    };
    const names = () => [...appData.allVanillaPackNames];

    describe.each(runs)("%s", (_name, run, needsAddon) => {
      beforeEach(() => {
        vi.spyOn(console, "log").mockImplementation(quiet);
        vi.spyOn(console, "error").mockImplementation(quiet);
      });
      const gateOnAddon = async (context: { skip: (reason: string) => void }) => {
        if (needsAddon && !(await addonAvailable())) context.skip("native addon unavailable");
      };

      it("keeps the newer scan's names when an older scan finishes last", async (context) => {
        await gateOnAddon(context);
        await write(path.join(dataDir, "manifest.txt"), "A.pack\n");
        const held = holdFirstLookup();
        const older = run();
        await held.reached;
        await run();
        expect(names()).toEqual(["A.pack"]);
        await write(path.join(dataDir, "manifest.txt"), "B.pack\n");
        held.release();
        await older;
        expect(names()).toEqual(["A.pack"]);
      });

      it("publishes nothing when the game changed", async (context) => {
        await gateOnAddon(context);
        await write(path.join(dataDir, "manifest.txt"), "A.pack\n");
        appData.allVanillaPackNames = new Set(["sentinel.pack"]);
        const held = holdFirstLookup();
        const older = run();
        await held.reached;
        asWritable(appData).currentGame = "rome2";
        appData.gamesToGameFolderPaths.rome2 = { ...appData.gamesToGameFolderPaths.wh3 };
        held.release();
        await older;
        expect(names()).toEqual(["sentinel.pack"]);
      });

      it("publishes nothing when the game folder of the same game changed", async (context) => {
        await gateOnAddon(context);
        await write(path.join(dataDir, "manifest.txt"), "A.pack\n");
        appData.allVanillaPackNames = new Set(["sentinel.pack"]);
        const held = holdFirstLookup();
        const older = run();
        await held.reached;
        appData.gamesToGameFolderPaths.wh3.gamePath = path.join(root, "moved-game");
        held.release();
        await older;
        expect(names()).toEqual(["sentinel.pack"]);
      });

      it("lets an older scan publish when the newer one failed before publishing", async (context) => {
        await gateOnAddon(context);
        await write(path.join(dataDir, "manifest.txt"), "A.pack\n");
        const held = holdFirstLookup();
        const older = run();
        await held.reached;
        const contentFolder = appData.gamesToGameFolderPaths.wh3.contentFolder;
        appData.gamesToGameFolderPaths.wh3.contentFolder = undefined;
        scanMocks.steamRoot = "";
        await expect(modFunctions.getModsFromTypeScript(quiet)).rejects.toThrow("Content folder not found");
        appData.gamesToGameFolderPaths.wh3.contentFolder = contentFolder;
        held.release();
        await older;
        expect(names()).toEqual(["A.pack"]);
      });

      it("keeps the names a newer scan published before it failed", async (context) => {
        await gateOnAddon(context);
        await write(path.join(dataDir, "manifest.txt"), "A.pack\n");
        const held = holdFirstLookup();
        const older = run();
        await held.reached;
        // The TypeScript scan publishes in its data stage and fails afterwards at the missing Workshop folder.
        await fs.rm(contentDir, { recursive: true });
        await expect(modFunctions.getModsFromTypeScript(quiet)).rejects.toThrow();
        expect(names()).toEqual(["A.pack"]);
        await write(path.join(dataDir, "manifest.txt"), "B.pack\n");
        await fs.mkdir(contentDir);
        held.release();
        await older;
        expect(names()).toEqual(["A.pack"]);
      });
    });

    it("publishes nothing when the data folder changed during the native command", async (context) => {
      if (!(await addonAvailable())) context.skip("native addon unavailable");
      vi.spyOn(console, "log").mockImplementation(quiet);
      await write(path.join(dataDir, "manifest.txt"), "A.pack\n");
      appData.allVanillaPackNames = new Set(["sentinel.pack"]);
      scanMocks.modScan = async (_args, real) => {
        const result = await real();
        appData.gamesToGameFolderPaths.wh3.dataFolder = path.join(root, "other-data");
        return result;
      };
      await modFunctions.getMods(quiet);
      expect(names()).toEqual(["sentinel.pack"]);
    });
  });
});
