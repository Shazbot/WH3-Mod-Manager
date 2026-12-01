import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import * as VDF from "@node-steam/vdf";

import {
  findSteamAppLocation,
  findSteamAppsFolder,
  findSteamAppsFolderSync,
  findSteamInstallPathSync,
  getCompatDataPrefixSync,
  getSteamInstallCandidates,
} from "../src/steamPaths";
import { findSteamAppLocationForMain, getLastUpdatedFromMain } from "../src/gamePathDiscovery";

const temporaryDirectories: string[] = [];

const makeHomeDirectory = async () => {
  const directory = await fs.promises.mkdtemp(path.join(os.tmpdir(), "whmm-steam-paths-"));
  temporaryDirectories.push(directory);
  return directory;
};

afterEach(async () => {
  await Promise.all(
    temporaryDirectories.splice(0).map((directory) => fs.promises.rm(directory, { recursive: true, force: true })),
  );
});

describe("Steam Linux path discovery", () => {
  it("includes native, Flatpak, and Snap locations", () => {
    const homeDirectory = "/home/test-user";
    const candidates = getSteamInstallCandidates("linux", homeDirectory);

    expect(candidates).toContain(path.join(homeDirectory, ".local", "share", "Steam"));
    expect(candidates).toContain(
      path.join(homeDirectory, ".var", "app", "com.valvesoftware.Steam", ".local", "share", "Steam"),
    );
    expect(candidates).toContain(path.join(homeDirectory, "snap", "steam", "common", ".steam", "steam"));
  });

  it("finds a game in a secondary Steam library", async () => {
    const homeDirectory = await makeHomeDirectory();
    const steamInstallPath = path.join(homeDirectory, ".local", "share", "Steam");
    const secondaryLibrary = path.join(homeDirectory, "Games", "SteamLibrary");
    await fs.promises.mkdir(path.join(steamInstallPath, "steamapps"), { recursive: true });
    await fs.promises.mkdir(path.join(secondaryLibrary, "steamapps"), { recursive: true });
    await fs.promises.writeFile(
      path.join(steamInstallPath, "steamapps", "libraryfolders.vdf"),
      `"libraryfolders"\n{\n\t"0"\n\t{\n\t\t"path"\t\t"${steamInstallPath.replaceAll("\\", "\\\\")}"\n\t}\n\t"1"\n\t{\n\t\t"path"\t\t"${secondaryLibrary.replaceAll("\\", "\\\\")}"\n\t}\n}\n`,
    );
    await fs.promises.writeFile(path.join(secondaryLibrary, "steamapps", "appmanifest_1142710.acf"), "manifest");

    expect(findSteamInstallPathSync("linux", homeDirectory)).toBe(steamInstallPath);
    expect(findSteamAppsFolderSync("1142710", steamInstallPath)).toBe(path.join(secondaryLibrary, "steamapps"));
    await expect(findSteamAppsFolder("1142710", steamInstallPath)).resolves.toBe(
      path.join(secondaryLibrary, "steamapps"),
    );
    expect(getCompatDataPrefixSync("1142710", path.join(secondaryLibrary, "steamapps"))).toBe(
      path.join(secondaryLibrary, "steamapps", "compatdata", "1142710", "pfx"),
    );
  });

  it("continues past an existing Steam root that does not contain the game", async () => {
    const homeDirectory = await makeHomeDirectory();
    const staleNativeRoot = path.join(homeDirectory, ".steam", "steam");
    const flatpakRoot = path.join(homeDirectory, ".var", "app", "com.valvesoftware.Steam", ".local", "share", "Steam");
    await fs.promises.mkdir(path.join(staleNativeRoot, "steamapps"), { recursive: true });
    await fs.promises.mkdir(path.join(flatpakRoot, "steamapps"), { recursive: true });
    await fs.promises.writeFile(path.join(flatpakRoot, "steamapps", "appmanifest_1142710.acf"), "manifest");

    expect(findSteamAppsFolderSync("1142710", undefined, "linux", homeDirectory)).toBe(
      path.join(flatpakRoot, "steamapps"),
    );
    await expect(findSteamAppsFolder("1142710", undefined, "linux", homeDirectory)).resolves.toBe(
      path.join(flatpakRoot, "steamapps"),
    );
    await expect(findSteamAppLocation("1142710", undefined, "linux", homeDirectory)).resolves.toEqual({
      steamInstallPath: flatpakRoot,
      steamAppsFolder: path.join(flatpakRoot, "steamapps"),
    });
  });

  it("keeps Rust and TypeScript discovery ordering on multiple libraries", async () => {
    const homeDirectory = await makeHomeDirectory();
    const steamInstallPath = path.join(homeDirectory, "Steam");
    const firstLibrary = path.join(homeDirectory, "LibraryTwo");
    const secondLibrary = path.join(homeDirectory, "LibraryTen");
    await fs.promises.mkdir(path.join(steamInstallPath, "steamapps"), { recursive: true });
    await fs.promises.mkdir(path.join(firstLibrary, "steamapps"), { recursive: true });
    await fs.promises.mkdir(path.join(secondLibrary, "steamapps"), { recursive: true });
    const escape = (value: string) => value.replaceAll("\\", "\\\\");
    await fs.promises.writeFile(
      path.join(steamInstallPath, "steamapps", "libraryfolders.vdf"),
      `"libraryfolders"\n{\n"10" "${escape(secondLibrary)}"\n"2"\n{\n"path" "${escape(firstLibrary)}"\n}\n}\n`,
    );
    await fs.promises.writeFile(path.join(firstLibrary, "steamapps", "appmanifest_1142710.acf"), "first");
    await fs.promises.writeFile(path.join(secondLibrary, "steamapps", "appmanifest_1142710.acf"), "second");

    const tsResult = await findSteamAppLocation("1142710", steamInstallPath, "linux", homeDirectory);
    const adapterResult = await findSteamAppLocationForMain("1142710", steamInstallPath, "linux", homeDirectory);
    expect(tsResult).toEqual({
      steamInstallPath,
      steamAppsFolder: path.join(firstLibrary, "steamapps"),
    });
    expect(adapterResult).toEqual(tsResult);
  });

  it("falls back to the install root when the library file or manifest is missing", async () => {
    const homeDirectory = await makeHomeDirectory();
    const steamInstallPath = path.join(homeDirectory, "Steam");
    await fs.promises.mkdir(path.join(steamInstallPath, "steamapps"), { recursive: true });
    await fs.promises.writeFile(path.join(steamInstallPath, "steamapps", "appmanifest_1142710.acf"), "manifest");

    await expect(findSteamAppLocationForMain("1142710", steamInstallPath, "linux", homeDirectory)).resolves.toEqual({
      steamInstallPath,
      steamAppsFolder: path.join(steamInstallPath, "steamapps"),
    });
    await expect(
      findSteamAppLocationForMain("999999", steamInstallPath, "linux", homeDirectory),
    ).resolves.toBeUndefined();
  });

  it("preserves LastUpdated parser values through the main adapter", async () => {
    const homeDirectory = await makeHomeDirectory();
    const manifestPath = path.join(homeDirectory, "appmanifest.acf");
    await fs.promises.writeFile(manifestPath, `"AppState"\n{\n"LastUpdated" "  "\n}\n`);

    const fallback = async () => VDF.parse(await fs.promises.readFile(manifestPath, "utf8")).AppState.LastUpdated;
    await expect(getLastUpdatedFromMain(manifestPath, fallback)).resolves.toBe(0);
    await fs.promises.writeFile(manifestPath, `"AppState"\n{\n"LastUpdated" "null"\n}\n`);
    await expect(getLastUpdatedFromMain(manifestPath, fallback)).resolves.toBeNull();
    await fs.promises.writeFile(manifestPath, `"AppState"\n{\n"LastUpdated" "-0"\n}\n`);
    expect(Object.is(await getLastUpdatedFromMain(manifestPath, fallback), -0)).toBe(true);
    await fs.promises.writeFile(manifestPath, `"AppState"\n{\n"LastUpdated" "Infinity"\n}\n`);
    await expect(getLastUpdatedFromMain(manifestPath, fallback)).resolves.toBe(Infinity);
    await fs.promises.writeFile(manifestPath, `"AppState"\n{\n"LastUpdated" "NaN"\n}\n`);
    await expect(getLastUpdatedFromMain(manifestPath, fallback)).resolves.toBe("NaN");
    await fs.promises.writeFile(manifestPath, `"AppState"\n{\n}\n`);
    await expect(getLastUpdatedFromMain(manifestPath, fallback)).resolves.toBeUndefined();
  });
});
