import { describe, expect, it } from "vitest";

import appReducer, { setModThumbnails, setMods } from "../src/appSlice";
import initialState from "../src/initialAppState";

const createMod = (path: string, imgPath: string): Mod => ({
  humanName: "Example",
  name: path.slice(path.lastIndexOf("/") + 1),
  path,
  imgPath,
  workshopId: "123",
  isEnabled: true,
  modDirectory: "/game/data",
  isInData: true,
  loadOrder: undefined,
  author: "",
  isDeleted: false,
  isMovie: false,
  size: 1,
  isSymbolicLink: false,
  tags: ["mod"],
});

describe("setModThumbnails", () => {
  it("sets and clears the thumbnail of the mods with that pack path, and nothing else", () => {
    const loaded = appReducer(
      { ...initialState },
      setMods([createMod("/game/data/a.pack", ""), createMod("/game/data/b.pack", "/game/data/b.png")]),
    );

    const added = appReducer(
      loaded,
      setModThumbnails([{ path: "/game/data/a.pack", imgPath: "/game/data/a.png", imgVersion: 5 }]),
    );
    for (const mods of [added.currentPreset.mods, added.allMods]) {
      expect(mods.map((mod) => [mod.imgPath, mod.imgVersion, mod.isEnabled])).toEqual([
        ["/game/data/a.png", 5, true],
        ["/game/data/b.png", undefined, true],
      ]);
    }

    const cleared = appReducer(added, setModThumbnails([{ path: "/game/data/b.pack", imgPath: "", imgVersion: 0 }]));
    for (const mods of [cleared.currentPreset.mods, cleared.allMods]) {
      expect(mods.map((mod) => mod.imgPath)).toEqual(["/game/data/a.png", ""]);
    }
  });
});
