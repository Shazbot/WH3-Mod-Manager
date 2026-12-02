// The checked deletes run in Rust when the addon is loaded (C5 part 3). This runs one table of scenarios through the
// Node implementation (`nodeImpl`) and the native one on identical fresh sandboxes: outcomes (status + exact reason)
// and the resulting folder listings must be equal. Skipped with the addon off (the other userModDelete tests cover
// the Node path).
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { getNativeBinding } from "../src/native/loader";
import { createMainCommands } from "../src/backend/main";
import {
  nodeImpl,
  removeDataEntry,
  removeHelperFolder,
  removeUserPack,
  removeWorkshopFolder,
  resetUploadFolder,
  userModDeleteNative,
  type DeleteRoots,
} from "../src/utility/userModDelete";

const native = getNativeBinding() !== undefined;
const isWindows = process.platform === "win32";
const MARKER = "whmm-user-mod-delete-native-test";

type Impl = Pick<
  typeof nodeImpl,
  "removeUserPack" | "removeDataEntry" | "removeWorkshopFolder" | "removeHelperFolder" | "resetUploadFolder"
>;
const nativeImpl: Impl = {
  removeUserPack,
  removeDataEntry,
  removeWorkshopFolder,
  removeHelperFolder,
  resetUploadFolder,
};

class Sandbox {
  readonly root = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-umd-par-"));
  private readonly junctions: string[] = [];

  constructor() {
    fs.writeFileSync(path.join(this.root, ".marker"), MARKER);
    for (const folder of ["game/data/modding", "ws/content/1142710", "custom", "other", "userData"]) {
      fs.mkdirSync(this.p(folder), { recursive: true });
    }
  }
  p = (relative: string) => path.join(this.root, ...relative.split("/"));
  write(relative: string, text = "pack") {
    const file = this.p(relative);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, text);
    return file;
  }
  junction(targetRelative: string, linkRelative: string) {
    const link = this.p(linkRelative);
    fs.mkdirSync(path.dirname(link), { recursive: true });
    fs.mkdirSync(this.p(targetRelative), { recursive: true });
    fs.symlinkSync(this.p(targetRelative), link, "junction");
    this.junctions.push(link);
  }
  roots(over: Partial<DeleteRoots> = {}): DeleteRoots {
    return {
      gamePath: this.p("game"),
      dataFolder: this.p("game/data"),
      contentFolder: this.p("ws/content/1142710"),
      customModFolders: [this.p("custom")],
      protectedFolders: [this.p("userData")],
      ...over,
    };
  }
  mod(file: string, spelled = file, extra: Partial<Mod> = {}): Mod {
    const stats = fs.lstatSync(file);
    return {
      name: path.basename(file),
      path: spelled,
      size: stats.size,
      lastChangedLocal: stats.mtimeMs,
      ...extra,
    } as Mod;
  }
  /** Every entry below the root, links as links (never followed), files with their size. */
  listing(): string[] {
    const out: string[] = [];
    const walk = (folder: string) => {
      for (const entry of fs.readdirSync(folder, { withFileTypes: true })) {
        const full = path.join(folder, entry.name);
        const relative = path.relative(this.root, full).replaceAll("\\", "/");
        if (entry.isSymbolicLink()) out.push(`${relative}|link`);
        else if (entry.isDirectory()) {
          out.push(`${relative}|dir`);
          walk(full);
        } else out.push(`${relative}|file|${fs.statSync(full).size}`);
      }
    };
    walk(this.root);
    return out.sort();
  }
  dispose() {
    expect(fs.readFileSync(path.join(this.root, ".marker"), "utf8")).toBe(MARKER);
    // links first, as links, so the recursive cleanup never leaves the sandbox
    for (const link of this.junctions) {
      try {
        fs.unlinkSync(link);
      } catch {
        try {
          fs.rmdirSync(link);
        } catch {
          /* already gone */
        }
      }
    }
    fs.rmSync(this.root, { recursive: true, force: true });
  }
}

/** The same real file spelled in the ways the lexical rules must cope with. */
const spellings = (file: string): Record<string, string> => {
  const dir = path.dirname(file);
  const base = path.basename(file);
  return {
    plain: file,
    upper: file.toUpperCase(),
    forwardSlashes: file.replaceAll("\\", "/"),
    verbatim: `\\\\?\\${file}`,
    repeatedSeparators: `${dir}\\\\${base}`,
    dotDot: `${dir}\\sub\\..\\${base}`,
    trailingSeparator: `${file}\\`,
    unc: /^[A-Za-z]:/.test(file) ? `\\\\localhost\\${file[0]}$${file.slice(2)}` : file,
  };
};
const spellingLabels = Object.keys(spellings("C:\\x\\a.pack"));

interface Scenario {
  name: string;
  setup?: (sandbox: Sandbox) => void;
  run: (impl: Impl, sandbox: Sandbox) => Promise<unknown>;
}

const scenarios: Scenario[] = [];
const add = (scenario: Scenario) => scenarios.push(scenario);
const workshopMod = (sb: Sandbox, relative = "ws/content/1142710/123/a.pack") =>
  ({ name: "x", path: sb.p(relative) }) as Mod;

const baseLayout = (sb: Sandbox) => {
  sb.write("game/data/a.pack");
  sb.write("game/data/b.pack");
  sb.write("game/data/c.txt", "text");
  sb.write("game/data/modding/m.pack");
  sb.write("game/data/sub/s.pack");
  sb.write("game/data2/a.pack");
  sb.write("custom/c.pack");
  sb.write("ws/content/1142710/123/a.pack");
  sb.write("ws/content/1142710/123/deep/x/y.bin", "deep");
  sb.write("ws/content/1142710/1234/a.pack");
  sb.write("ws/content/1142710/abc/a.pack");
  sb.write("ws/content/1142710/555", "a file named like an id");
  sb.write("ws/content/9999999/777/a.pack");
  sb.write("game/whmm_overwrites/o/o.pack");
  sb.write("game/data/whmm_uploads_42/up.pack");
  sb.write("game/data/whmm_uploads_42x/up.pack");
  fs.mkdirSync(sb.p("game/data/folder.pack"), { recursive: true });
};

// Delete Mod
for (const label of spellingLabels) {
  for (const [subject, relative] of [
    ["data", "game/data/a.pack"],
    ["modding", "game/data/modding/m.pack"],
    ["outside", "game/data/sub/s.pack"],
    ["prefix sibling", "game/data2/a.pack"],
    ["custom", "custom/c.pack"],
    ["Workshop", "ws/content/1142710/123/a.pack"],
  ] as const) {
    add({
      name: `removeUserPack ${subject}, ${label}`,
      run: (impl, sb) => {
        const real = sb.p(relative);
        return impl.removeUserPack(sb.mod(real, spellings(real)[label]), sb.roots());
      },
    });
  }
}
const rootVariants: Record<string, (sb: Sandbox) => Partial<DeleteRoots>> = {
  "root with other case, trailing separator and prefix": (sb) => ({
    dataFolder: `\\\\?\\${sb.p("game/data").toUpperCase()}\\`,
  }),
  "root with forward slashes and ..": (sb) => ({ dataFolder: sb.p("game/x/../data").replaceAll("\\", "/") }),
  "UNC roots": (sb) => ({ dataFolder: spellings(sb.p("game/data")).unc }),
  "no data folder": () => ({ dataFolder: undefined }),
  "empty data folder": () => ({ dataFolder: "" }),
  "the pack as a protected folder": (sb) => ({ protectedFolders: [sb.p("game/data/a.pack")] }),
  "a custom folder named like the pack": (sb) => ({ customModFolders: [sb.p("game/data/a.pack")] }),
  "another data folder": (sb) => ({ dataFolder: sb.p("game/data2") }),
};
for (const [label, mutate] of Object.entries(rootVariants)) {
  add({
    name: `removeUserPack with ${label}`,
    run: (impl, sb) => impl.removeUserPack(sb.mod(sb.p("game/data/a.pack")), sb.roots(mutate(sb))),
  });
}
for (const [name, relative] of [
  ["a text file", "game/data/c.txt"],
  ["a folder named .pack", "game/data/folder.pack"],
  ["a missing pack", "game/data/missing.pack"],
] as const) {
  add({
    name: `removeUserPack ${name}`,
    run: (impl, sb) =>
      impl.removeUserPack({ name: "x", path: sb.p(relative), size: 4, lastChangedLocal: 1 } as Mod, sb.roots()),
  });
}
add({ name: "removeUserPack without a mod", run: (impl, sb) => impl.removeUserPack(undefined, sb.roots()) });
add({
  name: "removeUserPack with an empty path",
  run: (impl, sb) => impl.removeUserPack({ name: "x", path: "" } as Mod, sb.roots()),
});
const staleVariants: Record<string, (file: string) => Partial<Mod>> = {
  "a stale size": (file) => ({ size: fs.lstatSync(file).size + 1 }),
  "a stale mtime": (file) => ({ lastChangedLocal: fs.lstatSync(file).mtimeMs + 2 }),
  "an mtime 0.5 ms off": (file) => ({ lastChangedLocal: fs.lstatSync(file).mtimeMs + 0.5 }),
  "a negative size": () => ({ size: -1, lastChangedLocal: undefined }),
  "no size and no mtime": () => ({ size: undefined, lastChangedLocal: undefined }),
  "NaN values": () => ({ size: Number.NaN, lastChangedLocal: Number.NaN }),
};
for (const [name, extra] of Object.entries(staleVariants)) {
  add({
    name: `removeUserPack with ${name}`,
    run: (impl, sb) => {
      const file = sb.p("game/data/a.pack");
      return impl.removeUserPack(sb.mod(file, file, extra(file)), sb.roots());
    },
  });
}
add({
  name: "removeUserPack with a read-only pack",
  setup: (sb) => fs.chmodSync(sb.p("game/data/a.pack"), 0o444),
  run: (impl, sb) => impl.removeUserPack(sb.mod(sb.p("game/data/a.pack")), sb.roots()),
});
add({
  name: "removeUserPack with a junction named x.pack",
  setup: (sb) => sb.junction("other/target", "game/data/x.pack"),
  run: (impl, sb) => impl.removeUserPack(sb.mod(sb.p("game/data/x.pack")), sb.roots()),
});
add({
  name: "removeUserPack with a stale junction named x.pack",
  setup: (sb) => sb.junction("other/target", "game/data/x.pack"),
  run: (impl, sb) => impl.removeUserPack(sb.mod(sb.p("game/data/x.pack"), undefined, { size: 3 }), sb.roots()),
});
add({
  name: "removeUserPack with a junction as the data folder",
  setup: (sb) => {
    fs.rmSync(sb.p("game/data"), { recursive: true });
    sb.write("other/real/a.pack");
    sb.junction("other/real", "game/data");
  },
  run: (impl, sb) => impl.removeUserPack(sb.mod(sb.p("game/data/a.pack")), sb.roots()),
});

// Unicode folder names: the comparison lower-cases like JS and the OS decides which entries are the same
for (const [name, onDisk, requested] of [
  ["dotted I, sigma and sharp s", "İΣß", "İσß"],
  ["final sigma", "AΣ", "Aς"],
  ["sigma in the middle", "ΑΣΑ", "ασα"],
] as const) {
  add({
    name: `removeUserPack with ${name} in the data folder`,
    setup: (sb) => {
      sb.write(`${onDisk}/data/a.pack`);
    },
    run: (impl, sb) => {
      const real = sb.p(`${onDisk}/data/a.pack`);
      const asked = sb.p(`${requested}/data/a.pack`);
      return impl.removeUserPack(sb.mod(real, asked), sb.roots({ dataFolder: sb.p(`${onDisk}/data`) }));
    },
  });
}

// Clean data
for (const label of spellingLabels) {
  for (const [subject, relative, allowModding] of [
    ["data", "game/data/a.pack", false],
    ["modding, not allowed", "game/data/modding/m.pack", false],
    ["modding, allowed", "game/data/modding/m.pack", true],
    ["outside", "game/data/sub/s.pack", true],
  ] as const) {
    add({
      name: `removeDataEntry ${subject}, ${label}`,
      run: (impl, sb) => impl.removeDataEntry(spellings(sb.p(relative))[label], sb.roots(), allowModding),
    });
  }
}
for (const [name, relative] of [
  ["a text file", "game/data/c.txt"],
  ["a folder named .pack", "game/data/folder.pack"],
  ["a missing pack", "game/data/missing.pack"],
  ["a custom pack", "custom/c.pack"],
  ["an empty path", ""],
] as const) {
  add({
    name: `removeDataEntry ${name}`,
    run: (impl, sb) => impl.removeDataEntry(relative ? sb.p(relative) : "", sb.roots(), true),
  });
}
add({
  name: "removeDataEntry without a data folder",
  run: (impl, sb) => impl.removeDataEntry(sb.p("game/data/a.pack"), sb.roots({ dataFolder: undefined }), true),
});
add({
  name: "removeDataEntry with a junction named x.pack",
  setup: (sb) => sb.junction("other/target", "game/data/x.pack"),
  run: (impl, sb) => impl.removeDataEntry(sb.p("game/data/x.pack"), sb.roots(), false),
});
add({
  name: "removeDataEntry of a pack that is a root",
  run: (impl, sb) =>
    impl.removeDataEntry(sb.p("game/data/a.pack"), sb.roots({ protectedFolders: [sb.p("game/data/a.pack")] }), false),
});

// Unsubscribe / force resubscribe
for (const label of spellingLabels) {
  add({
    name: `removeWorkshopFolder 123, ${label}`,
    run: (impl, sb) => {
      const real = sb.p("ws/content/1142710/123/a.pack");
      return impl.removeWorkshopFolder(sb.mod(real, spellings(real)[label]), sb.roots());
    },
  });
}
for (const [name, relative] of [
  ["1234", "ws/content/1142710/1234/a.pack"],
  ["a non-numeric folder", "ws/content/1142710/abc/a.pack"],
  ["a file named like an id", "ws/content/1142710/555/a.pack"],
  ["a missing id folder", "ws/content/1142710/321/a.pack"],
  ["a nested pack", "ws/content/1142710/123/deep/x/y.bin"],
  ["a pack straight in the content folder", "ws/content/1142710/a.pack"],
  ["another game's folder", "ws/content/9999999/777/a.pack"],
  ["a pack in data", "game/data/a.pack"],
  ["a prefix of the content folder", "ws/content/114271099/123/a.pack"],
] as const) {
  add({
    name: `removeWorkshopFolder ${name}`,
    run: (impl, sb) => impl.removeWorkshopFolder(workshopMod(sb, relative), sb.roots()),
  });
}
const contentVariants: Record<string, (sb: Sandbox) => Partial<DeleteRoots>> = {
  "no content folder": () => ({ contentFolder: undefined }),
  "content folder with a trailing separator, other case": (sb) => ({
    contentFolder: `${sb.p("ws/content/1142710").toUpperCase()}\\\\`,
  }),
  "the id folder protected": (sb) => ({ protectedFolders: [sb.p("ws/content/1142710/123")] }),
  "the id folder as a custom folder": (sb) => ({ customModFolders: [sb.p("ws/content/1142710/123")] }),
};
for (const [name, mutate] of Object.entries(contentVariants)) {
  add({
    name: `removeWorkshopFolder with ${name}`,
    run: (impl, sb) => impl.removeWorkshopFolder(workshopMod(sb), sb.roots(mutate(sb))),
  });
}
add({
  name: "removeWorkshopFolder without a path",
  run: (impl, sb) => impl.removeWorkshopFolder({ name: "x", path: "" } as Mod, sb.roots()),
});
add({
  name: "removeWorkshopFolder with a read-only file inside",
  setup: (sb) => {
    fs.chmodSync(sb.p("ws/content/1142710/123/deep/x/y.bin"), 0o444);
    fs.chmodSync(sb.p("ws/content/1142710/123/a.pack"), 0o444);
  },
  run: (impl, sb) => impl.removeWorkshopFolder(workshopMod(sb), sb.roots()),
});
add({
  name: "removeWorkshopFolder with a junction as the folder",
  setup: (sb) => {
    fs.rmSync(sb.p("ws/content/1142710/123"), { recursive: true });
    sb.write("other/ws_target/inner.pack", "keep");
    sb.junction("other/ws_target", "ws/content/1142710/123");
  },
  run: (impl, sb) => impl.removeWorkshopFolder(workshopMod(sb), sb.roots()),
});
add({
  name: "removeWorkshopFolder with a junction nested inside",
  setup: (sb) => {
    sb.write("other/nested/deep/inner.pack", "keep");
    sb.junction("other/nested", "ws/content/1142710/123/deep/link");
  },
  run: (impl, sb) => impl.removeWorkshopFolder(workshopMod(sb), sb.roots()),
});
add({
  name: "removeWorkshopFolder with a junction as the content folder",
  setup: (sb) => {
    fs.renameSync(sb.p("ws/content/1142710"), sb.p("other/real_content"));
    sb.junction("other/real_content", "ws/content/1142710");
  },
  run: (impl, sb) => impl.removeWorkshopFolder(workshopMod(sb), sb.roots()),
});

// helper and upload folders
for (const [name, relative] of [
  ["a folder", "game/whmm_overwrites"],
  ["a missing folder", "game/whmm_missing"],
  ["a plain file", "ws/content/1142710/555"],
] as const) {
  add({ name: `removeHelperFolder ${name}`, run: async (impl, sb) => impl.removeHelperFolder(sb.p(relative)) });
}
add({
  name: "removeHelperFolder with a junction",
  setup: (sb) => {
    sb.write("other/overwrites_target/o.pack", "keep");
    sb.junction("other/overwrites_target", "game/whmm_overwrites_link");
  },
  run: async (impl, sb) => impl.removeHelperFolder(sb.p("game/whmm_overwrites_link")),
});
for (const [name, relative] of [
  ["its id folder", "game/data/whmm_uploads_42"],
  ["a missing id folder", "game/data/whmm_uploads_7"],
  ["a folder with a letter after the id", "game/data/whmm_uploads_42x"],
  ["no id", "game/data/whmm_uploads_"],
  ["another case", "game/data/WHMM_UPLOADS_42"],
  ["the helper folder", "game/whmm_overwrites"],
  ["the data folder", "game/data"],
  ["the id folder with a nested ..", "game/data/whmm_uploads_42/sub/.."],
  ["an Arabic-Indic digit", "game/data/whmm_uploads_\u0664\u0662"],
] as const) {
  add({ name: `resetUploadFolder ${name}`, run: (impl, sb) => impl.resetUploadFolder(sb.p(relative)) });
}
add({
  name: "resetUploadFolder with a junction",
  setup: (sb) => {
    sb.write("other/up_target/u.pack", "keep");
    sb.junction("other/up_target", "game/data/whmm_uploads_9");
  },
  run: (impl, sb) => impl.resetUploadFolder(sb.p("game/data/whmm_uploads_9")),
});
add({
  name: "resetUploadFolder with a junction nested inside",
  setup: (sb) => {
    sb.write("other/up_target/u.pack", "keep");
    sb.junction("other/up_target", "game/data/whmm_uploads_42/link");
  },
  run: (impl, sb) => impl.resetUploadFolder(sb.p("game/data/whmm_uploads_42")),
});

const outcomeOf = async (run: () => Promise<unknown>) => {
  try {
    return { value: await run() };
  } catch {
    return { threw: true };
  }
};

afterEach(() => vi.restoreAllMocks());

describe.skipIf(!native || !isWindows)("native checked deletes equal the Node ones", () => {
  it("has a table of scenarios", () => {
    expect(scenarios.length).toBeGreaterThan(100);
  });

  it.each(scenarios.map((scenario) => [scenario.name, scenario] as const))("%s", async (_name, scenario) => {
    const nodeSandbox = new Sandbox();
    const nativeSandbox = new Sandbox();
    try {
      for (const sb of [nodeSandbox, nativeSandbox]) {
        baseLayout(sb);
        scenario.setup?.(sb);
      }
      expect(nodeSandbox.listing()).toEqual(nativeSandbox.listing());
      const viaNode = await outcomeOf(() => scenario.run(nodeImpl, nodeSandbox));
      const viaNative = await outcomeOf(() => scenario.run(nativeImpl, nativeSandbox));
      expect(viaNative).toEqual(viaNode);
      expect(nativeSandbox.listing()).toEqual(nodeSandbox.listing());
    } finally {
      nodeSandbox.dispose();
      nativeSandbox.dispose();
    }
  });
});

describe.skipIf(!native)("the native path is the one used when the addon is loaded", () => {
  const spyCommands = () => {
    const real = createMainCommands();
    const calls: string[] = [];
    const wrap =
      <K extends keyof typeof real>(name: K) =>
      (...args: never[]) => {
        calls.push(name);
        return (real[name] as (...a: never[]) => unknown)(...args);
      };
    vi.spyOn(userModDeleteNative, "commands").mockImplementation(
      () =>
        ({
          modFilesRemoveUserPack: wrap("modFilesRemoveUserPack"),
          modFilesRemoveDataEntry: wrap("modFilesRemoveDataEntry"),
          modFilesRemoveWorkshopFolder: wrap("modFilesRemoveWorkshopFolder"),
          modFilesRemoveHelperFolder: wrap("modFilesRemoveHelperFolder"),
          modFilesRemoveUploadFolder: wrap("modFilesRemoveUploadFolder"),
        }) as never,
    );
    return calls;
  };
  const nodeDeletes = () => [
    vi.spyOn(fs.promises, "unlink"),
    vi.spyOn(fs.promises, "rm"),
    vi.spyOn(fs.promises, "rmdir"),
  ];

  it("calls the Rust command for every removal and none of Node's delete functions", async () => {
    const sb = new Sandbox();
    try {
      baseLayout(sb);
      const calls = spyCommands();
      const deletes = nodeDeletes();
      expect(await removeUserPack(sb.mod(sb.p("game/data/a.pack")), sb.roots())).toEqual({ ok: true });
      expect(await removeDataEntry(sb.p("game/data/b.pack"), sb.roots(), false)).toEqual({ ok: true });
      expect(await removeWorkshopFolder(workshopMod(sb), sb.roots())).toEqual({ ok: true });
      await removeHelperFolder(sb.p("game/whmm_overwrites"));
      expect(await resetUploadFolder(sb.p("game/data/whmm_uploads_42"))).toEqual({ ok: true });
      expect(calls).toEqual([
        "modFilesRemoveUserPack",
        "modFilesRemoveDataEntry",
        "modFilesRemoveWorkshopFolder",
        "modFilesRemoveHelperFolder",
        "modFilesRemoveUploadFolder",
      ]);
      for (const spy of deletes) expect(spy).not.toHaveBeenCalled();
      for (const gone of [
        "game/data/a.pack",
        "game/data/b.pack",
        "ws/content/1142710/123",
        "game/whmm_overwrites",
        "game/data/whmm_uploads_42",
      ]) {
        expect(fs.existsSync(sb.p(gone))).toBe(false);
      }
    } finally {
      sb.dispose();
    }
  });

  it("throws on a native failure and never falls back to Node", async () => {
    const sb = new Sandbox();
    try {
      baseLayout(sb);
      const boom = () => Promise.reject(new Error("backend exploded"));
      vi.spyOn(userModDeleteNative, "commands").mockImplementation(
        () =>
          ({
            modFilesRemoveUserPack: boom,
            modFilesRemoveDataEntry: boom,
            modFilesRemoveWorkshopFolder: boom,
            modFilesRemoveHelperFolder: boom,
            modFilesRemoveUploadFolder: boom,
          }) as never,
      );
      const deletes = nodeDeletes();
      const before = sb.listing();
      await expect(removeUserPack(sb.mod(sb.p("game/data/a.pack")), sb.roots())).rejects.toThrow("backend exploded");
      await expect(removeDataEntry(sb.p("game/data/a.pack"), sb.roots(), false)).rejects.toThrow("backend exploded");
      await expect(removeWorkshopFolder(workshopMod(sb), sb.roots())).rejects.toThrow("backend exploded");
      await expect(removeHelperFolder(sb.p("game/whmm_overwrites"))).rejects.toThrow("backend exploded");
      await expect(resetUploadFolder(sb.p("game/data/whmm_uploads_42"))).rejects.toThrow("backend exploded");
      for (const spy of deletes) expect(spy).not.toHaveBeenCalled();
      expect(sb.listing()).toEqual(before);
    } finally {
      sb.dispose();
    }
  });

  it("throws for a relative path instead of resolving it against the cwd", async () => {
    const sb = new Sandbox();
    try {
      baseLayout(sb);
      await expect(removeUserPack({ name: "x", path: "data\\a.pack", size: 4 } as Mod, sb.roots())).rejects.toThrow();
      await expect(removeDataEntry("data\\a.pack", sb.roots(), false)).rejects.toThrow();
      expect(fs.existsSync(sb.p("game/data/a.pack"))).toBe(true);
    } finally {
      sb.dispose();
    }
  });
});
