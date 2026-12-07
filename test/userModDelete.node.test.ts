import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { getNativeBinding } from "../src/native/loader";
import {
  findListedPack,
  findListedWorkshopMod,
  isDirectChildOf,
  isInScannedModFolder,
  normalizePathForCompare,
  removeDataEntry,
  removeDataLinkPointingAt,
  removeHelperFolder,
  removeUserPack,
  removeWorkshopFolder,
  uploadFolderFor,
  type DeleteRoots,
} from "../src/utility/userModDelete";

const isWindows = process.platform === "win32";
let root = "";
const junctions: string[] = [];
const MARKER = "whmm-user-mod-delete-test";

const sandbox = {
  game: () => path.join(root, "game"),
  data: () => path.join(root, "game", "data"),
  modding: () => path.join(root, "game", "data", "modding"),
  content: () => path.join(root, "ws", "content", "1142710"),
  custom: () => path.join(root, "custom"),
  other: () => path.join(root, "other"),
};
const roots = (): DeleteRoots => ({
  gamePath: sandbox.game(),
  dataFolder: sandbox.data(),
  contentFolder: sandbox.content(),
  customModFolders: [sandbox.custom()],
  protectedFolders: [path.join(root, "userData")],
});

/** Every delete is preceded by this: the marker the test wrote must exist and the paths must lie inside the sandbox. */
const guard = (...paths: string[]) => {
  expect(fs.readFileSync(path.join(root, ".marker"), "utf8")).toBe(MARKER);
  const prefix = path.resolve(root).toLowerCase() + path.sep;
  for (const target of paths) expect(path.resolve(target).toLowerCase().startsWith(prefix)).toBe(true);
};

const write = (file: string, text = "pack") => {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, text);
  return file;
};
const exists = (target: string) => {
  try {
    fs.lstatSync(target);
    return true;
  } catch {
    return false;
  }
};
const junction = (target: string, link: string) => {
  fs.mkdirSync(path.dirname(link), { recursive: true });
  fs.symlinkSync(target, link, "junction");
  junctions.push(link);
};
const modOf = (file: string, extra: Partial<Mod> = {}): Mod => {
  const stats = fs.lstatSync(file);
  return {
    name: path.basename(file),
    path: file,
    workshopId: "",
    isInData: true,
    isDeleted: false,
    size: stats.size,
    lastChangedLocal: stats.mtimeMs,
    isSymbolicLink: stats.isSymbolicLink(),
    ...extra,
  } as Mod;
};
const workshopMod = (file: string, id: string) =>
  modOf(file, { workshopId: id, isInData: false, sourceKind: "workshop" });

const removeLinksUnder = (folder: string) => {
  if (!exists(folder)) return;
  for (const entry of fs.readdirSync(folder, { withFileTypes: true })) {
    const full = path.join(folder, entry.name);
    if (entry.isSymbolicLink()) {
      try {
        fs.unlinkSync(full);
      } catch {
        fs.rmdirSync(full);
      }
    } else if (entry.isDirectory()) removeLinksUnder(full);
  }
};

beforeEach(() => {
  root = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-umd-"));
  fs.writeFileSync(path.join(root, ".marker"), MARKER);
  for (const folder of [sandbox.data(), sandbox.modding(), sandbox.content(), sandbox.custom(), sandbox.other()]) {
    fs.mkdirSync(folder, { recursive: true });
  }
});

afterEach(() => {
  // Links go first, as links, so recursive cleanup never walks into a target outside the sandbox.
  for (const link of junctions.splice(0)) {
    if (!exists(link)) continue;
    try {
      fs.unlinkSync(link);
    } catch {
      fs.rmdirSync(link);
    }
  }
  removeLinksUnder(root);
  guard(root + path.sep + "x");
  fs.rmSync(root, { recursive: true, force: true });
});

describe("path comparison", () => {
  it("is exact on the parent, never a prefix", () => {
    expect(isDirectChildOf("/a/data", "/a/data/x.pack")).toBe(true);
    expect(isDirectChildOf("/a/data", "/a/data2/x.pack")).toBe(false);
    expect(isDirectChildOf("/a/data", "/a/data/sub/x.pack")).toBe(false);
    expect(isDirectChildOf("/a/data", "/a/data")).toBe(false);
    expect(isDirectChildOf("/a/data", "/a/data/../x.pack")).toBe(false);
    expect(isDirectChildOf("", "/a/x.pack")).toBe(false);
  });

  it.skipIf(!isWindows)("ignores case, trailing separators and the \\\\?\\ prefix on Windows", () => {
    expect(normalizePathForCompare("\\\\?\\K:\\Game\\Data\\")).toBe("k:\\game\\data");
    expect(isDirectChildOf("k:\\game\\DATA\\", "\\\\?\\K:\\Game\\data\\a.pack")).toBe(true);
    expect(isDirectChildOf("K:\\game\\data", "K:\\game\\data2\\a.pack")).toBe(false);
  });
});

describe("the mod list lookups", () => {
  it("find only what main lists, for the current game", () => {
    const dataPack = write(path.join(sandbox.data(), "a.pack"));
    const ws = write(path.join(sandbox.content(), "123", "w.pack"));
    const otherGameWs = write(path.join(root, "ws", "content", "1142710_rome", "999", "r.pack"));
    const listed = [modOf(dataPack), workshopMod(ws, "123"), workshopMod(otherGameWs, "999")];
    expect(findListedPack(listed, dataPack)?.path).toBe(dataPack);
    expect(findListedPack(listed, path.join(sandbox.data(), "..", "data", "a.pack"))?.path).toBe(dataPack);
    expect(findListedPack(listed, path.join(sandbox.data(), "missing.pack"))).toBeUndefined();
    expect(findListedPack(listed, undefined)).toBeUndefined();
    expect(findListedWorkshopMod(listed, "123", sandbox.content())?.path).toBe(ws);
    expect(findListedWorkshopMod(listed, "12", sandbox.content())).toBeUndefined();
    expect(findListedWorkshopMod(listed, "999", sandbox.content())).toBeUndefined();
    expect(findListedWorkshopMod(listed, "", sandbox.content())).toBeUndefined();
  });

  it("knows the folders the scan lists", () => {
    expect(isInScannedModFolder(path.join(sandbox.data(), "a.pack"), roots())).toBe(true);
    expect(isInScannedModFolder(path.join(sandbox.modding(), "a.pack"), roots())).toBe(true);
    expect(isInScannedModFolder(path.join(sandbox.custom(), "sub", "a.pack"), roots())).toBe(true);
    expect(isInScannedModFolder(path.join(sandbox.custom(), "sub", "deep", "a.pack"), roots())).toBe(false);
    expect(isInScannedModFolder(path.join(sandbox.other(), "a.pack"), roots())).toBe(false);
  });
});

describe("Delete Mod (removeUserPack)", () => {
  it.each([
    ["data", () => sandbox.data()],
    ["modding", () => sandbox.modding()],
  ])("removes a pack in %s", async (_name, folder) => {
    const file = write(path.join(folder(), "a.pack"));
    const sibling = write(path.join(folder(), "a.json"), "{}");
    guard(file);
    expect(await removeUserPack(modOf(file), roots())).toEqual({ ok: true });
    expect(exists(file)).toBe(false);
    expect(exists(sibling)).toBe(true);
  });

  it.skipIf(!isWindows)(
    "accepts a root written with other case, a trailing separator and a \\\\?\\ prefix",
    async () => {
      const file = write(path.join(sandbox.data(), "a.pack"));
      const odd = { ...roots(), dataFolder: "\\\\?\\" + sandbox.data().toUpperCase() + "\\" };
      guard(file);
      expect(await removeUserPack(modOf(file), odd)).toEqual({ ok: true });
      expect(exists(file)).toBe(false);
    },
  );

  it.each([
    ["a similar folder name", () => path.join(root, "game", "data2", "a.pack")],
    ["a custom folder", () => path.join(sandbox.custom(), "a.pack")],
    ["a Workshop folder", () => path.join(sandbox.content(), "123", "a.pack")],
    ["a nested folder in data", () => path.join(sandbox.data(), "sub", "a.pack")],
    ["a path that leaves data with ..", () => path.join(sandbox.data(), "..", "other", "a.pack")],
  ])("refuses a pack in %s", async (_name, file) => {
    const pack = write(file());
    guard(pack);
    expect((await removeUserPack(modOf(pack), roots())).ok).toBe(false);
    expect(exists(pack)).toBe(true);
  });

  it("refuses roots, folders, drive roots and non-packs", async () => {
    const keep = write(path.join(sandbox.data(), "keep.pack"));
    const folderNamedPack = path.join(sandbox.data(), "x.pack");
    write(path.join(folderNamedPack, "inner.txt"));
    const text = write(path.join(sandbox.data(), "readme.txt"));
    guard(keep, folderNamedPack, text);
    for (const target of [
      sandbox.data(),
      sandbox.modding(),
      sandbox.content(),
      sandbox.custom(),
      sandbox.game(),
      path.join(root, "userData"),
      path.parse(root).root,
      folderNamedPack,
      text,
    ]) {
      const result = await removeUserPack({ ...modOf(keep), path: target, name: path.basename(target) }, roots());
      expect(result.ok, target).toBe(false);
    }
    expect(await removeUserPack(undefined, roots())).toMatchObject({ ok: false });
    expect(exists(path.join(folderNamedPack, "inner.txt"))).toBe(true);
    expect(exists(sandbox.data())).toBe(true);
    expect(exists(text)).toBe(true);
  });

  it("refuses a stale entry: gone or replaced", async () => {
    const gone = write(path.join(sandbox.data(), "gone.pack"));
    const replaced = write(path.join(sandbox.data(), "replaced.pack"), "old");
    const touched = write(path.join(sandbox.data(), "touched.pack"), "same");
    const goneMod = modOf(gone);
    const replacedMod = modOf(replaced);
    const touchedMod = modOf(touched);
    guard(gone, replaced, touched);
    fs.rmSync(gone);
    fs.writeFileSync(replaced, "a much longer replacement");
    fs.utimesSync(touched, new Date(Date.now() + 60_000), new Date(Date.now() + 60_000));
    expect((await removeUserPack(goneMod, roots())).ok).toBe(false);
    expect((await removeUserPack(replacedMod, roots())).ok).toBe(false);
    expect((await removeUserPack(touchedMod, roots())).ok).toBe(false);
    expect(exists(replaced)).toBe(true);
    expect(exists(touched)).toBe(true);
  });

  it("removes a junction named x.pack as a link and keeps its target", async () => {
    const target = path.join(sandbox.other(), "target-folder");
    const inner = write(path.join(target, "inner.txt"), "keep me");
    const link = path.join(sandbox.data(), "x.pack");
    junction(target, link);
    guard(link, inner);
    // A link is listed with its own lstat, as the scan does.
    expect(await removeUserPack(modOf(link), roots())).toEqual({ ok: true });
    expect(exists(link)).toBe(false);
    expect(fs.readFileSync(inner, "utf8")).toBe("keep me");
  });

  it("removes a file symlink as a link and keeps its target", async (context) => {
    const target = write(path.join(sandbox.custom(), "real.pack"), "real");
    const link = path.join(sandbox.data(), "real.pack");
    try {
      fs.symlinkSync(target, link, "file");
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "EPERM") throw error;
      context.skip("this Windows account cannot create file symbolic links");
      return;
    }
    guard(link, target);
    expect(await removeUserPack(modOf(link), roots())).toEqual({ ok: true });
    expect(exists(link)).toBe(false);
    expect(fs.readFileSync(target, "utf8")).toBe("real");
  });

  it("keeps working when the data folder is itself a junction to another folder", async () => {
    fs.rmSync(sandbox.data(), { recursive: true });
    const real = path.join(sandbox.other(), "real_data");
    const file = write(path.join(real, "a.pack"));
    junction(real, sandbox.data());
    guard(file);
    expect(await removeUserPack(modOf(path.join(sandbox.data(), "a.pack")), roots())).toEqual({ ok: true });
    expect(exists(file)).toBe(false);
    expect(exists(real)).toBe(true);
  });
});

describe("Clean data (removeDataEntry)", () => {
  it("removes a file or link whose parent is exactly data, and modding only when allowed", async () => {
    const inData = write(path.join(sandbox.data(), "a.pack"));
    const inModding = write(path.join(sandbox.modding(), "b.pack"));
    guard(inData, inModding);
    expect((await removeDataEntry(inModding, roots(), false)).ok).toBe(false);
    expect(exists(inModding)).toBe(true);
    expect(await removeDataEntry(inData, roots(), false)).toEqual({ ok: true });
    expect(await removeDataEntry(inModding, roots(), true)).toEqual({ ok: true });
  });

  it("refuses folders, other places and non-packs", async () => {
    const folder = path.join(sandbox.data(), "x.pack");
    const inner = write(path.join(folder, "inner.txt"));
    const custom = write(path.join(sandbox.custom(), "a.pack"));
    const similar = write(path.join(root, "game", "data2", "a.pack"));
    guard(folder, custom, similar);
    for (const target of [
      folder,
      sandbox.data(),
      custom,
      similar,
      path.join(sandbox.data(), "..", "other", "a.pack"),
    ]) {
      expect((await removeDataEntry(target, roots(), true)).ok, target).toBe(false);
    }
    expect(exists(inner)).toBe(true);
    expect(exists(custom)).toBe(true);
    expect(exists(similar)).toBe(true);
  });
});

describe("Unsubscribe and force resubscribe (removeWorkshopFolder)", () => {
  it("removes the whole numeric folder, with several packs and extra files", async () => {
    const folder = path.join(sandbox.content(), "1234567");
    const main = write(path.join(folder, "a.pack"));
    write(path.join(folder, "b.pack"));
    write(path.join(folder, "readme.txt"));
    write(path.join(folder, "sub", "deep.bin"));
    const neighbour = write(path.join(sandbox.content(), "123456", "n.pack"));
    guard(folder, neighbour);
    expect(await removeWorkshopFolder(workshopMod(main, "1234567"), roots())).toEqual({ ok: true });
    expect(exists(folder)).toBe(false);
    expect(exists(neighbour)).toBe(true);
    expect(exists(sandbox.content())).toBe(true);
  });

  it("removes a Shogun 2 legacy layout (<id>\\*_legacy.bin plus the generated pack)", async () => {
    const folder = path.join(sandbox.content(), "555");
    write(path.join(folder, "item_legacy.bin"), "bin");
    const generated = write(path.join(folder, "item.pack"));
    guard(folder);
    expect(await removeWorkshopFolder(workshopMod(generated, "555"), roots())).toEqual({ ok: true });
    expect(exists(folder)).toBe(false);
  });

  it("leaves a non-numeric folder alone", async () => {
    const folder = path.join(sandbox.content(), "my_manual_copy");
    const pack = write(path.join(folder, "a.pack"));
    guard(folder);
    expect((await removeWorkshopFolder(workshopMod(pack, "my_manual_copy"), roots())).ok).toBe(false);
    expect(exists(pack)).toBe(true);
  });

  it("never removes data, content, game or another game's folder", async () => {
    const dataPack = write(path.join(sandbox.data(), "a.pack"));
    const contentPack = write(path.join(sandbox.content(), "a.pack"));
    const deeper = write(path.join(sandbox.content(), "123", "sub", "a.pack"));
    const otherGame = write(path.join(root, "ws", "content", "other", "123", "a.pack"));
    guard(dataPack, contentPack, deeper, otherGame);
    for (const pack of [dataPack, contentPack, deeper, otherGame]) {
      expect((await removeWorkshopFolder(workshopMod(pack, "123"), roots())).ok, pack).toBe(false);
    }
    expect(exists(sandbox.data())).toBe(true);
    expect(exists(dataPack)).toBe(true);
    expect(exists(contentPack)).toBe(true);
    expect(exists(path.join(sandbox.content(), "123", "sub"))).toBe(true);
    expect(exists(otherGame)).toBe(true);
  });

  it("treats 1234 and 123 as different folders", async () => {
    const longer = write(path.join(sandbox.content(), "1234", "a.pack"));
    const shorter = write(path.join(sandbox.content(), "123", "a.pack"));
    guard(longer, shorter);
    expect(await removeWorkshopFolder(workshopMod(shorter, "123"), roots())).toEqual({ ok: true });
    expect(exists(longer)).toBe(true);
    expect(exists(path.dirname(shorter))).toBe(false);
  });

  it("removes a junction as the Workshop folder as a link, keeping its target", async () => {
    const target = path.join(sandbox.other(), "real_ws");
    const inner = write(path.join(target, "a.pack"), "keep me");
    const link = path.join(sandbox.content(), "777");
    junction(target, link);
    guard(link, inner);
    expect(await removeWorkshopFolder(workshopMod(path.join(link, "a.pack"), "777"), roots())).toEqual({ ok: true });
    expect(exists(link)).toBe(false);
    expect(fs.readFileSync(inner, "utf8")).toBe("keep me");
  });

  it("removes a junction nested inside the folder as a link, never walking into its target", async () => {
    const target = path.join(sandbox.other(), "precious");
    const inner = write(path.join(target, "deep", "precious.txt"), "keep me");
    const pack = write(path.join(sandbox.content(), "888", "a.pack"));
    junction(target, path.join(sandbox.content(), "888", "nested"));
    guard(pack, inner);
    expect(await removeWorkshopFolder(workshopMod(pack, "888"), roots())).toEqual({ ok: true });
    expect(exists(path.join(sandbox.content(), "888"))).toBe(false);
    expect(fs.readFileSync(inner, "utf8")).toBe("keep me");
  });

  it("keeps working when the content folder is itself a junction", async () => {
    fs.rmSync(sandbox.content(), { recursive: true });
    const real = path.join(sandbox.other(), "library_content");
    const pack = write(path.join(real, "999", "a.pack"));
    junction(real, sandbox.content());
    guard(pack);
    expect(
      await removeWorkshopFolder(workshopMod(path.join(sandbox.content(), "999", "a.pack"), "999"), roots()),
    ).toEqual({
      ok: true,
    });
    expect(exists(path.join(real, "999"))).toBe(false);
    expect(exists(real)).toBe(true);
  });
});

describe("the data link (removeDataLinkPointingAt)", () => {
  const symlinkOrSkip = (target: string, link: string, context: { skip: (reason: string) => void }) => {
    try {
      fs.symlinkSync(target, link, "file");
      return true;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "EPERM") throw error;
      context.skip("this Windows account cannot create file symbolic links");
      return false;
    }
  };

  it("removes a link that points at the deleted pack, even when that pack is gone", async (context) => {
    const deleted = path.join(sandbox.content(), "123", "a.pack");
    fs.mkdirSync(path.dirname(deleted), { recursive: true });
    const link = path.join(sandbox.data(), "a.pack");
    fs.writeFileSync(deleted, "x");
    if (!symlinkOrSkip(deleted, link, context)) return;
    fs.rmSync(deleted);
    guard(link);
    expect(removeDataLinkPointingAt(sandbox.data(), deleted)).toEqual({ ok: true });
    expect(exists(link)).toBe(false);
  });

  it.skipIf(!isWindows)("compares case-insensitively and resolves relative targets", async (context) => {
    const deleted = path.join(sandbox.content(), "123", "a.pack");
    const target = write(deleted);
    const link = path.join(sandbox.data(), "a.pack");
    if (!symlinkOrSkip(path.relative(sandbox.data(), target), link, context)) return;
    guard(link);
    expect(removeDataLinkPointingAt(sandbox.data(), deleted.toUpperCase())).toEqual({ ok: true });
    expect(exists(link)).toBe(false);
  });

  it("runs the synchronous native export when the addon is loaded, Node otherwise", async (context) => {
    const binding = getNativeBinding();
    const spy = binding ? vi.spyOn(binding, "removeDataLinkPointingAt") : undefined;
    const deleted = write(path.join(sandbox.content(), "123", "a.pack"));
    const link = path.join(sandbox.data(), "a.pack");
    if (!symlinkOrSkip(deleted, link, context)) return;
    guard(link);
    const outcome = removeDataLinkPointingAt(sandbox.data(), deleted);
    expect(outcome).toEqual({ ok: true });
    expect(outcome).not.toBeInstanceOf(Promise);
    expect(exists(link)).toBe(false);
    if (spy) {
      expect(spy).toHaveBeenCalledTimes(1);
      spy.mockRestore();
    }
    // a name with no link is a refusal in both modes
    expect(removeDataLinkPointingAt(sandbox.data(), deleted)).toEqual({
      ok: false,
      reason: "no link of that name in data",
    });
  });

  it("keeps a link that points elsewhere, and real files", async (context) => {
    const elsewhere = write(path.join(sandbox.custom(), "a.pack"), "custom");
    const link = path.join(sandbox.data(), "a.pack");
    if (!symlinkOrSkip(elsewhere, link, context)) return;
    guard(link);
    expect(removeDataLinkPointingAt(sandbox.data(), path.join(sandbox.content(), "123", "a.pack")).ok).toBe(false);
    expect(exists(link)).toBe(true);
    expect(fs.readFileSync(elsewhere, "utf8")).toBe("custom");
    fs.rmSync(link);
    const real = write(path.join(sandbox.data(), "a.pack"), "a real mod");
    expect(removeDataLinkPointingAt(sandbox.data(), path.join(sandbox.content(), "123", "a.pack")).ok).toBe(false);
    expect(fs.readFileSync(real, "utf8")).toBe("a real mod");
  });
});

describe("helper folders", () => {
  it("removes whmm_overwrites as a link when it is one", async () => {
    const target = path.join(sandbox.other(), "overwrites_target");
    const inner = write(path.join(target, "o.pack"), "keep me");
    const link = path.join(sandbox.game(), "whmm_overwrites");
    junction(target, link);
    guard(link, inner);
    await removeHelperFolder(link);
    expect(exists(link)).toBe(false);
    expect(fs.readFileSync(inner, "utf8")).toBe("keep me");
  });

  it("builds the upload folder only for numeric ids", () => {
    const mod = modOf(write(path.join(sandbox.data(), "a.pack")));
    expect(uploadFolderFor(mod, "123")).toBe(path.join(sandbox.data(), "whmm_uploads_123"));
    for (const id of ["", "1\\..\\x", "../x", "12a", undefined, 5]) expect(uploadFolderFor(mod, id)).toBeUndefined();
  });
});
