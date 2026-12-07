import * as path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import appData from "../src/appData";
import { getSavesFolderPath } from "../src/gameSaves";

vi.mock("electron", () => ({
  app: { getPath: (name: string) => (name === "home" ? "/home/tester" : "/home/tester/.config") },
}));

const realPlatform = process.platform;
const setPlatform = (value: NodeJS.Platform) => Object.defineProperty(process, "platform", { value });

afterEach(() => {
  setPlatform(realPlatform);
  appData.gamesToSteamAppsFolderPaths = {} as typeof appData.gamesToSteamAppsFolderPaths;
});

const savesTail = path.join("The Creative Assembly", "Warhammer3", "save_games");

describe("getSavesFolderPath", () => {
  it("builds the Windows path from appData without any Steam discovery", async () => {
    setPlatform("win32");
    const discover = vi.fn();
    expect(await getSavesFolderPath(discover)).toBe(path.join("/home/tester/.config", savesTail));
    expect(discover).not.toHaveBeenCalled();
  });

  it("uses the library found by the injected discovery for the Linux Proton prefix and caches it", async () => {
    setPlatform("linux");
    const library = path.join("/mnt", "games", "SteamLibrary", "steamapps");
    const discover = vi.fn(async () => ({ steamInstallPath: "/steam", steamAppsFolder: library }));
    expect(await getSavesFolderPath(discover)).toBe(
      path.join(
        library,
        "compatdata",
        "1142710",
        "pfx",
        "drive_c",
        "users",
        "steamuser",
        "AppData",
        "Roaming",
        savesTail,
      ),
    );
    expect(discover).toHaveBeenCalledWith("1142710", undefined, "linux", "/home/tester");
    await getSavesFolderPath(discover);
    expect(discover).toHaveBeenCalledTimes(1);
  });

  it("falls back to the default Steam prefix when discovery finds nothing", async () => {
    setPlatform("linux");
    expect(await getSavesFolderPath(async () => undefined)).toBe(
      path.join(
        "/home/tester",
        ".local/share/Steam/steamapps/compatdata/1142710/pfx/drive_c/users/steamuser/AppData/Roaming",
        savesTail,
      ),
    );
  });
});
