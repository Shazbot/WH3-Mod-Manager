import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const scanMocks = vi.hoisted(() => ({ steamRoot: "" }));

vi.mock("../src/gamePathDiscovery", () => ({
  findSteamAppLocationForMain: async () => ({
    steamInstallPath: scanMocks.steamRoot,
    steamAppsFolder: scanMocks.steamRoot,
  }),
  getSteamInstallPathFromMain: async () => scanMocks.steamRoot,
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
      if (!(await nativeFs.readdir(folder)).some((name) => name.endsWith("_legacy.bin"))) return undefined;
      await nativeFs.writeFile(path.join(folder, `${id}.pack`), "legacy-pack-bytes");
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
  appData.currentGame = "wh3";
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
    expect(custom.mergedModsData).toBeNull();
    expect(Object.hasOwn(custom, "mergedModsData")).toBe(true);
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
    appData.currentGame = "wh3";
    await modFunctions.getMods(quiet);
    expect([...appData.allVanillaPackNames]).toContain(gameToManifest.wh3![0]);

    appData.currentGame = "rome2";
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

    appData.currentGame = "attila";
    appData.gamesToGameFolderPaths.attila = {
      ...appData.gamesToGameFolderPaths.wh3,
      gamePath: gameDir,
      dataFolder: dataDir,
      contentFolder: contentDir,
    };
    await modFunctions.getMods(quiet);
    expect([...appData.allVanillaPackNames]).toContain("charlemagne.pack");
  });

  it("logs a pack lstat failure and retains its fallback fields", async () => {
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
    const logs: string[] = [];
    const mods = await modFunctions.getMods((message) => logs.push(message));
    for (const name of ["bad-stat.pack", "bad-content.pack", "bad-custom-stat.pack"]) {
      const mod = mods.find((item) => item.name === name)!;
      expect(mod.lastChangedLocal).toBeUndefined();
      expect(mod.size).toBe(-1);
      expect(mod.isSymbolicLink).toBe(false);
    }
    expect(mods.find((item) => item.name === "bad-content.pack")?.subbedTime).toBe(contentDirectoryStat.birthtimeMs);
    expect(logs.filter((message) => message.includes("synthetic lstat failure"))).toHaveLength(3);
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
});
