import * as path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import appData from "../src/appData";
import { closeSavesWatcher, getSavesFolderPath, setupSavesWatcher } from "../src/gameSaves";
import { writableAppData } from "./helpers/writableAppData";

const watched = vi.hoisted(() => ({ opened: 0, closed: 0 }));
vi.mock("../src/utility/watchNative", () => ({
  SAVES_FILTERS: {},
  watchFiles: () => {
    watched.opened += 1;
    const handle: Record<string, unknown> = {
      on: () => handle,
      close: async () => {
        watched.closed += 1;
      },
    };
    return handle;
  },
}));
vi.mock("electron", () => ({
  app: { getPath: (name: string) => (name === "home" ? "/home/tester" : "/home/tester/.config") },
}));

const realPlatform = process.platform;
const setPlatform = (value: NodeJS.Platform) => Object.defineProperty(process, "platform", { value });

afterEach(() => {
  setPlatform(realPlatform);
  writableAppData().gamesToSteamAppsFolderPaths = {} as typeof appData.gamesToSteamAppsFolderPaths;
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

describe("the saves watcher on quit", () => {
  it("closes the watcher, and a setup that is still waiting gives up", async () => {
    watched.opened = 0;
    watched.closed = 0;
    setPlatform("win32");
    await setupSavesWatcher(() => undefined);
    expect(watched).toEqual({ opened: 1, closed: 0 });
    await closeSavesWatcher();
    expect(watched).toEqual({ opened: 1, closed: 1 });
    const pending = setupSavesWatcher(() => undefined);
    await closeSavesWatcher();
    await pending;
    expect(watched.opened).toBe(1);
    await closeSavesWatcher();
    expect(watched.closed).toBe(1);
  });
});
