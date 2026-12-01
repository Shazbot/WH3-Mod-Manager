// Opt-in real-data comparison of `getMods` before (TypeScript scan, the C1 commit) and after (Rust `mod_scan`) C2.
// Skipped, and reads no real path, unless WHMM_MODSCAN_MODE, WHMM_MODSCAN_GAME and WHMM_MODSCAN_OUT are set.
//
// The same file runs in both trees, each in its own process:
//   WHMM_MODSCAN_MODE=dump     REFERENCE tree: runs the TypeScript scan and saves the complete result to OUT.
//   WHMM_MODSCAN_MODE=compare  NEW tree: runs the native scan and compares it with WHMM_MODSCAN_REF (a dump file).
//   WHMM_MODSCAN_GAME=wh3|rome2, WHMM_MODSCAN_OUT=<folder, must exist>, WHMM_MODSCAN_LABEL=<text for the report>.
// The game and Workshop roots are fixed below. Custom folders are never configured, so custom mods are NOT covered.
// A difference fails the test and names the exact path and both values; nothing is sorted, rounded or dropped.
// Everything is read-only: Node writes are blocked during the scan, `ensureLegacyWorkshopPack` is replaced by a stub that
// records and throws, the Steam worker and the network are blocked, and the app's userData is a fresh folder in OUT.
import * as nodeCrypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import https from "node:https";
import path from "node:path";
import * as zlib from "node:zlib";
import { describe, expect, it, vi } from "vitest";

const MODE = process.env.WHMM_MODSCAN_MODE;
const GAME = process.env.WHMM_MODSCAN_GAME;
const OUT = process.env.WHMM_MODSCAN_OUT;
const REF = process.env.WHMM_MODSCAN_REF;
const LABEL = process.env.WHMM_MODSCAN_LABEL ?? "";
const ENABLED = (MODE === "dump" || MODE === "compare") && (GAME === "wh3" || GAME === "rome2") && !!OUT;

const ROOTS = {
  wh3: {
    game: "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III",
    workshop: "K:\\SteamLibrary\\steamapps\\workshop\\content\\1142710",
  },
  rome2: {
    game: "E:\\SteamLibrary\\steamapps\\common\\Total War Rome II",
    workshop: "E:\\SteamLibrary\\steamapps\\workshop\\content\\214950",
  },
} as const;

const state = vi.hoisted(() => ({
  userData: "",
  legacyCalls: [] as string[],
  commands: [] as { name: string; supported?: boolean; error?: string }[],
}));

vi.mock("electron", () => {
  const stub = (): unknown =>
    new Proxy(function () {}, {
      get: (_target, property) => (property === "then" ? undefined : stub()),
      apply: () => undefined,
      construct: () => ({}),
    });
  return {
    app: {
      getPath: (name: string) => (name === "userData" ? state.userData : `${state.userData}\\${name}`),
      getVersion: () => "0.0.0",
      getName: () => "wh3mm",
      getAppPath: () => process.cwd(),
      getLocale: () => "en-US",
      isPackaged: false,
      on: () => undefined,
      once: () => undefined,
      whenReady: () => Promise.resolve(),
    },
    ipcMain: { removeHandler: () => undefined, handle: () => undefined, on: () => undefined },
    BrowserWindow: Object.assign(stub() as object, { getAllWindows: () => [], getFocusedWindow: () => null }),
    shell: stub(),
    default: {},
  };
});
vi.mock("electron-fetch", () => ({
  default: () => {
    throw new Error("network access is blocked");
  },
}));
vi.mock("../src/steamWorker", () => ({
  forkSteamWorker: () => {
    throw new Error("the Steam worker is blocked");
  },
}));
vi.mock("../src/utility/legacyWorkshopPack", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../src/utility/legacyWorkshopPack")>()),
  ensureLegacyWorkshopPack: async (folder: string) => {
    state.legacyCalls.push(folder);
    throw new Error("legacy Workshop conversion is blocked");
  },
}));
// Records every backend command (name, and whether `mod_scan` said `supported`); the reference must never call mod_scan.
vi.mock("../src/backend/native", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../src/backend/native")>();
  return {
    ...actual,
    createNativeBackend: (...params: Parameters<typeof actual.createNativeBackend>) => {
      const backend = actual.createNativeBackend(...params);
      const command = async (name: string, args: string, requestId: string | null) => {
        const entry: { name: string; supported?: boolean; error?: string } = { name };
        state.commands.push(entry);
        try {
          const json = await backend.command(name, args, requestId);
          if (name === "mod_scan") entry.supported = JSON.parse(json).supported;
          return json;
        } catch (error) {
          entry.error = String(error);
          throw error;
        }
      };
      return new Proxy(backend, {
        get: (target, property) => {
          if (property === "command") return command;
          const value = Reflect.get(target, property);
          return typeof value === "function" ? value.bind(target) : value;
        },
      });
    },
  };
});

// ---- Exact encoding: plain JSON would lose `undefined`, so every non-JSON value is a tagged object. ----

type Enc = string | number | boolean | null | { $: string; v?: unknown };

const encode = (value: unknown, where: string): Enc => {
  if (value === null || typeof value === "string" || typeof value === "boolean") return value;
  if (value === undefined) return { $: "u" };
  if (typeof value === "number") {
    if (Number.isFinite(value) && !Object.is(value, -0)) return value;
    return { $: "num", v: Object.is(value, -0) ? "-0" : String(value) };
  }
  if (Array.isArray(value)) {
    const items: Enc[] = [];
    for (let index = 0; index < value.length; index++) {
      if (!(index in value)) throw new Error(`sparse array at ${where}[${index}]`);
      items.push(encode(value[index], `${where}[${index}]`));
    }
    return { $: "arr", v: items };
  }
  if (value instanceof Set) return { $: "set", v: [...value].map((item, i) => encode(item, `${where}{${i}}`)) };
  if (typeof value === "object") {
    const proto = Object.getPrototypeOf(value);
    if (proto !== Object.prototype && proto !== null) throw new Error(`unsupported object type at ${where}`);
    return {
      $: "obj",
      v: Object.keys(value).map((key) => [key, encode((value as Record<string, unknown>)[key], `${where}.${key}`)]),
    };
  }
  throw new Error(`unsupported ${typeof value} at ${where}`);
};

const show = (value: unknown): string => {
  const text = JSON.stringify(value) ?? "undefined";
  return text.length > 240 ? `${text.slice(0, 240)}...` : text;
};

interface Difference {
  path: string;
  a: string;
  b: string;
}

/** The first difference between two encoded values, or null. `a` is the reference, `b` the new result. */
const diff = (a: unknown, b: unknown, where: string): Difference | null => {
  const at = (x: unknown, y: unknown): Difference => ({ path: where, a: show(x), b: show(y) });
  const tag = (x: unknown) => (x !== null && typeof x === "object" ? (x as { $: string }).$ : typeof x);
  if (tag(a) !== tag(b)) return at(a, b);
  if (a === null || typeof a !== "object") return Object.is(a, b) ? null : at(a, b);
  const av = (a as { v?: unknown }).v;
  const bv = (b as { v?: unknown }).v;
  switch ((a as { $: string }).$) {
    case "u":
      return null;
    case "num":
      return av === bv ? null : at(a, b);
    case "arr":
    case "set": {
      const x = av as unknown[];
      const y = bv as unknown[];
      for (let i = 0; i < Math.min(x.length, y.length); i++) {
        const found = diff(x[i], y[i], `${where}[${i}]`);
        if (found) return found;
      }
      return x.length === y.length ? null : { path: `${where}.length`, a: String(x.length), b: String(y.length) };
    }
    case "obj": {
      const x = av as [string, unknown][];
      const y = bv as [string, unknown][];
      for (let i = 0; i < Math.min(x.length, y.length); i++) {
        if (x[i][0] !== y[i][0]) {
          return {
            path: `${where}{key ${i}}`,
            a: `${x[i][0]} (keys ${show(x.map((e) => e[0]))})`,
            b: `${y[i][0]} (keys ${show(y.map((e) => e[0]))})`,
          };
        }
        const found = diff(x[i][1], y[i][1], `${where}.${x[i][0]}`);
        if (found) return found;
      }
      return x.length === y.length
        ? null
        : { path: `${where}{keys}`, a: show(x.map((e) => e[0])), b: show(y.map((e) => e[0])) };
    }
  }
  throw new Error(`unknown tag at ${where}`);
};

// ---- Proof that `diff` detects each kind of change, on copies in memory. ----

const flipLastBit = (value: number): number => {
  const view = new DataView(new ArrayBuffer(8));
  view.setFloat64(0, value);
  view.setBigUint64(0, view.getBigUint64(0) ^ 1n);
  return view.getFloat64(0);
};

const findNumber = (tree: unknown, pathParts: (string | number)[]): (string | number)[] | null => {
  if (typeof tree === "number") return pathParts;
  if (tree === null || typeof tree !== "object") return null;
  const node = tree as { $: string; v?: unknown };
  if (node.$ === "arr") {
    for (let i = 0; i < (node.v as unknown[]).length; i++) {
      const found = findNumber((node.v as unknown[])[i], [...pathParts, "v", i]);
      if (found) return found;
    }
  } else if (node.$ === "obj") {
    for (let i = 0; i < (node.v as unknown[]).length; i++) {
      const found = findNumber((node.v as [string, unknown][])[i][1], [...pathParts, "v", i, 1]);
      if (found) return found;
    }
  }
  return null;
};

const resolve = (
  tree: unknown,
  parts: (string | number)[],
): { parent: Record<string | number, unknown>; key: string | number } => {
  let current = tree as Record<string | number, unknown>;
  for (const part of parts.slice(0, -1)) current = current[part] as Record<string | number, unknown>;
  return { parent: current, key: parts[parts.length - 1] };
};

interface Dump {
  mods: Enc;
  vanilla: Enc;
}

const diffDump = (a: Dump, b: Dump): Difference | null =>
  diff(a.mods, b.mods, "mods") ?? diff(a.vanilla, b.vanilla, "allVanillaPackNames");

/** Applies each change to a copy of the real result and requires `diff` to find it. Returns what was proved. */
const proveComparison = (real: Dump): string[] => {
  const proved: string[] = [];
  const expectDifference = (name: string, mutate: (copy: Dump) => void, expectedPathPart?: string) => {
    const copy = JSON.parse(JSON.stringify(real)) as Dump;
    mutate(copy);
    const found = diffDump(real, copy);
    if (!found) throw new Error(`comparison proof failed: ${name} was not detected`);
    if (expectedPathPart && !found.path.includes(expectedPathPart)) {
      throw new Error(`comparison proof failed: ${name} was reported at ${found.path}, not ${expectedPathPart}`);
    }
    proved.push(`${name}: ${found.path}`);
  };
  const modList = (copy: Dump) => (copy.mods as { v: Enc[] }).v;
  const modPairs = (mod: Enc) => (mod as { v: [string, Enc][] }).v;

  if (diffDump(real, JSON.parse(JSON.stringify(real)))) throw new Error("comparison proof failed: false difference");
  proved.push("identical copy: no difference");

  const numberPath = findNumber(real.mods, ["mods"]);
  if (!numberPath) throw new Error("comparison proof needs a number in the result");
  expectDifference(
    "number changed in its last bit",
    (copy) => {
      const { parent, key } = resolve(copy, numberPath);
      parent[key] = flipLastBit(parent[key] as number);
    },
    "mods[",
  );

  const undefinedHolder = (copy: Dump) =>
    modList(copy)
      .map(modPairs)
      .find((pairs) => pairs.some(([, value]) => (value as { $?: string })?.$ === "u"));
  if (!undefinedHolder(real)) throw new Error("comparison proof needs a key with an undefined value");
  expectDifference("missing key instead of undefined", (copy) => {
    const pairs = undefinedHolder(copy)!;
    pairs.splice(
      pairs.findIndex(([, value]) => (value as { $?: string })?.$ === "u"),
      1,
    );
  });
  expectDifference("null instead of undefined", (copy) => {
    const pair = undefinedHolder(copy)!.find(([, value]) => (value as { $?: string })?.$ === "u")!;
    pair[1] = null;
  });
  if (modList(real).length < 2) throw new Error("comparison proof needs at least two mods");
  expectDifference(
    "swapped mods",
    (copy) => {
      const list = modList(copy);
      [list[0], list[list.length - 1]] = [list[list.length - 1], list[0]];
    },
    "mods[0]",
  );
  expectDifference(
    "swapped keys",
    (copy) => {
      const pairs = modPairs(modList(copy)[0]);
      [pairs[0], pairs[1]] = [pairs[1], pairs[0]];
    },
    "mods[0]",
  );
  expectDifference(
    "missing mod",
    (copy) => {
      modList(copy).pop();
    },
    "mods",
  );
  expectDifference(
    "changed vanilla name",
    (copy) => {
      const names = (copy.vanilla as { v: Enc[] }).v;
      if (!names.length) throw new Error("comparison proof needs a vanilla pack name");
      names[0] = `${String(names[0])}x`;
    },
    "allVanillaPackNames",
  );
  return proved;
};

// ---- Guards ----

const WRITE_NAMES = [
  "writeFile",
  "appendFile",
  "copyFile",
  "link",
  "symlink",
  "rename",
  "unlink",
  "rm",
  "rmdir",
  "mkdir",
  "utimes",
  "lutimes",
  "truncate",
  "mkdtemp",
  "cp",
  "createWriteStream",
];

const installWriteGuard = (violations: string[]) => {
  const restore: (() => void)[] = [];
  const guard = (target: Record<string, unknown>) => {
    for (const base of WRITE_NAMES) {
      for (const name of [base, `${base}Sync`]) {
        const original = target[name];
        if (typeof original !== "function") continue;
        target[name] = (...args: unknown[]) => {
          violations.push(`${name}(${String(args[0])})`);
          throw new Error(`write blocked: ${name}`);
        };
        restore.push(() => {
          target[name] = original;
        });
      }
    }
  };
  guard(fs as unknown as Record<string, unknown>);
  guard(fs.promises as unknown as Record<string, unknown>);
  return () => restore.forEach((undo) => undo());
};

const installReaddirSpy = (record: (dir: string) => void) => {
  const restore: (() => void)[] = [];
  const spy = (target: Record<string, unknown>, name: string) => {
    const original = target[name] as (...args: unknown[]) => unknown;
    target[name] = function (this: unknown, ...args: unknown[]) {
      record(String(args[0]));
      return original.apply(this, args);
    };
    restore.push(() => {
      target[name] = original;
    });
  };
  spy(fs as unknown as Record<string, unknown>, "readdir");
  spy(fs as unknown as Record<string, unknown>, "readdirSync");
  spy(fs.promises as unknown as Record<string, unknown>, "readdir");
  return () => restore.forEach((undo) => undo());
};

const blockNetwork = () => {
  const restore: (() => void)[] = [];
  const block = (target: Record<string, unknown>, name: string) => {
    const original = target[name];
    target[name] = () => {
      throw new Error(`network access is blocked: ${name}`);
    };
    restore.push(() => {
      target[name] = original;
    });
  };
  block(http as unknown as Record<string, unknown>, "request");
  block(http as unknown as Record<string, unknown>, "get");
  block(https as unknown as Record<string, unknown>, "request");
  block(https as unknown as Record<string, unknown>, "get");
  block(globalThis as unknown as Record<string, unknown>, "fetch");
  return () => restore.forEach((undo) => undo());
};

const sha256File = (file: string) => nodeCrypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex");
const normalize = (p: string) => path.resolve(p).toLowerCase();

describe.skipIf(!ENABLED)("mod scan real data", () => {
  it("scans and saves or compares the complete getMods result", { timeout: 1_200_000 }, async () => {
    const roots = ROOTS[GAME as "wh3" | "rome2"];
    const dataRoot = path.join(roots.game, "data");
    const moddingRoot = path.join(dataRoot, "modding");
    const label = LABEL || MODE!;
    const outFolder = OUT!;
    if (!fs.statSync(outFolder).isDirectory()) throw new Error("WHMM_MODSCAN_OUT must be an existing folder");
    const tag = `${label}-${GAME}-${MODE}`;
    state.userData = path.join(outFolder, `userData-${tag}-${process.pid}`);
    fs.mkdirSync(state.userData);

    // Read-only safety check before any scan: a Workshop folder with a `_legacy.bin` and no pack would be converted.
    const workshopFolders = fs
      .readdirSync(roots.workshop, { withFileTypes: true })
      .filter((entry) => entry.isDirectory());
    let noPackFolders = 0;
    const legacyBlockers: string[] = [];
    for (const entry of workshopFolders) {
      const names = fs.readdirSync(path.join(roots.workshop, entry.name));
      if (names.some((name) => name.endsWith(".pack"))) continue;
      noPackFolders++;
      if (names.some((name) => name.toLowerCase().endsWith("_legacy.bin"))) legacyBlockers.push(entry.name);
    }
    if (legacyBlockers.length) {
      throw new Error(
        `stopped before the scan: ${legacyBlockers.length} Workshop folder(s) have a _legacy.bin and no pack: ${legacyBlockers.join(", ")}`,
      );
    }

    const appData = (await import("../src/appData")).default;
    const modFunctions = await import("../src/modFunctions");
    const loader = await import("../src/native/loader");
    appData.currentGame = GAME as "wh3" | "rome2";
    appData.gamesToGameFolderPaths[GAME!] = {
      gamePath: roots.game,
      dataFolder: dataRoot,
      contentFolder: roots.workshop,
      customModFolders: [],
    } as (typeof appData.gamesToGameFolderPaths)[string];

    const logs: string[] = [];
    const writeViolations: string[] = [];
    const rootReads = { data: 0, modding: 0, workshop: 0 };
    const consoleErrors: string[] = [];
    let consoleLogCalls = 0;
    const realConsole = { log: console.log, error: console.error };
    console.log = () => {
      consoleLogCalls++;
    };
    console.error = (...args: unknown[]) => {
      consoleErrors.push(args.map(String).join(" "));
    };
    const unblockNetwork = blockNetwork();
    const unspy = installReaddirSpy((dir) => {
      const normalized = normalize(dir);
      if (normalized === normalize(dataRoot)) rootReads.data++;
      else if (normalized === normalize(moddingRoot)) rootReads.modding++;
      else if (normalized === normalize(roots.workshop)) rootReads.workshop++;
    });
    const unguard = installWriteGuard(writeViolations);
    let mods: Mod[];
    const started = performance.now();
    try {
      mods = await modFunctions.getMods((message) => logs.push(message));
    } finally {
      unguard();
      unspy();
      unblockNetwork();
      console.log = realConsole.log;
      console.error = realConsole.error;
    }
    const scanMs = performance.now() - started;
    expect(writeViolations).toEqual([]);

    const modScanCommands = state.commands.filter((command) => command.name === "mod_scan");
    const addonPath = loader.getNativePath?.();
    const side = {
      mode: MODE,
      addonPath: addonPath ?? null,
      addonSha256: addonPath ? sha256File(addonPath) : null,
      modScanCommands: modScanCommands.length,
      modScanSupported: modScanCommands.map((command) => command.supported),
      commands: state.commands.map((command) => command.name),
      rootReads,
      legacyCalls: state.legacyCalls.length,
      consoleErrors: consoleErrors.length,
      nativeFallbackErrors: consoleErrors.filter((message) => message.includes("Native mod scan")).length,
    };

    // Proof that each side ran the scanner it should.
    if (MODE === "compare") {
      expect(side.modScanCommands, "mod_scan runs exactly once").toBe(1);
      expect(side.modScanSupported).toEqual([true]);
      expect(side.nativeFallbackErrors).toBe(0);
      expect(rootReads, "Node must not list the data or Workshop root").toEqual({ data: 0, modding: 0, workshop: 0 });
    } else {
      expect(side.modScanCommands, "the reference must not call mod_scan").toBe(0);
      expect(rootReads.data, "the reference reads the data root with Node").toBeGreaterThan(0);
      expect(rootReads.workshop, "the reference reads the Workshop root with Node").toBeGreaterThan(0);
    }

    // Coverage.
    const kind = (mod: Mod) =>
      mod.sourceKind === "data" ? (mod.isInModding ? "modding" : "data") : (mod.sourceKind ?? "unknown");
    const kinds: Record<string, number> = { modding: 0, data: 0, workshop: 0, custom: 0 };
    let symlinks = 0;
    let thumbnails = 0;
    let sidecars = 0;
    for (const mod of mods) {
      kinds[kind(mod)] = (kinds[kind(mod)] ?? 0) + 1;
      if (mod.isSymbolicLink) symlinks++;
      if (mod.imgPath) thumbnails++;
      if (mod.mergedModsData) sidecars++;
    }
    // How many Workshop mods have a saved subscription time (a count only; no account or file content is printed).
    let subscriptionTimes: number | string = "unknown";
    try {
      const { getSteamInstallPathFromMain } = await import("../src/gamePathDiscovery");
      const { parseWorkshopSubscriptionTimes } = await import("../src/workshopSubscriptions");
      const { gameToSteamId } = await import("../src/supportedGames");
      const steamRoot = await getSteamInstallPathFromMain();
      const subscribed = new Set<string>();
      if (steamRoot) {
        const userdata = path.join(steamRoot, "userdata");
        for (const entry of fs.readdirSync(userdata, { withFileTypes: true })) {
          if (!entry.isDirectory() || !/^\d+$/.test(entry.name)) continue;
          const file = path.join(
            userdata,
            entry.name,
            "ugc",
            `${gameToSteamId[GAME as "wh3" | "rome2"]}_subscriptions.vdf`,
          );
          if (!fs.existsSync(file)) continue;
          for (const [id] of parseWorkshopSubscriptionTimes(fs.readFileSync(file, "utf8"))) subscribed.add(id);
        }
        subscriptionTimes = mods.filter(
          (mod) => mod.sourceKind === "workshop" && subscribed.has(mod.workshopId),
        ).length;
      }
    } catch {
      // Left as "unknown".
    }
    const coverage = {
      mods: mods.length,
      byKind: kinds,
      symlinks,
      thumbnails,
      sidecarJson: sidecars,
      workshopWithSubscriptionTime: subscriptionTimes,
      workshopFoldersWithoutPack: noPackFolders,
      covered: Object.keys(kinds).filter((name) => kinds[name] > 0),
      // An empty group is not covered, whatever the comparison says.
      notCovered: [
        ...Object.keys(kinds).filter((name) => kinds[name] === 0),
        ...Object.entries({ symlinks, thumbnails, sidecarJson: sidecars, workshopFoldersWithoutPack: noPackFolders })
          .filter(([, count]) => count === 0)
          .map(([name]) => name),
        ...(subscriptionTimes === 0 ? ["workshopWithSubscriptionTime"] : []),
      ],
      customFoldersConfigured: 0,
      notes: ["custom mods are never covered by real data (no custom folders are configured)"],
    };
    expect(mods.length, "an empty result is not a match").toBeGreaterThan(0);
    if (GAME === "wh3") expect(kinds.workshop, "WH3 must have Workshop mods").toBeGreaterThan(0);

    const result: Dump = {
      mods: encode(mods, "mods"),
      vanilla: encode(appData.allVanillaPackNames, "allVanillaPackNames"),
    };
    // Through JSON, exactly as a dump file would be read back.
    const live = JSON.parse(JSON.stringify(result)) as Dump;
    const report: Record<string, unknown> = {
      label,
      game: GAME,
      mode: MODE,
      node: process.version,
      scanMs,
      side,
      coverage,
      logMessages: logs.length,
      consoleLogCalls,
      consoleErrorMessages: consoleErrors.length,
      comparisonProof: proveComparison(live),
    };

    if (MODE === "dump") {
      fs.writeFileSync(
        path.join(outFolder, `dump-${label}-${GAME}.json.gz`),
        zlib.gzipSync(JSON.stringify({ result: live, logs, side, coverage })),
      );
      fs.writeFileSync(path.join(outFolder, `report-${tag}.json`), JSON.stringify(report, null, 2));
      return;
    }

    expect(REF, "WHMM_MODSCAN_REF is required to compare").toBeTruthy();
    const reference = JSON.parse(zlib.gunzipSync(fs.readFileSync(REF!)).toString("utf8")) as {
      result: Dump;
      logs: string[];
      side: { modScanCommands: number; legacyCalls: number };
      coverage: { mods: number };
    };
    report.reference = { file: REF, side: reference.side, mods: reference.coverage.mods };
    const found = diffDump(reference.result, live);
    const sortedA = [...reference.logs].sort();
    const sortedB = [...logs].sort();
    const logsEqual = reference.logs.length === logs.length && reference.logs.every((line, i) => line === logs[i]);
    const logsSameMultiset = sortedA.length === sortedB.length && sortedA.every((line, i) => line === sortedB[i]);
    report.logs = {
      referenceCount: reference.logs.length,
      newCount: logs.length,
      identical: logsEqual,
      orderOnlyDifference: !logsEqual && logsSameMultiset,
    };
    report.legacyCalls = { reference: reference.side.legacyCalls, new: side.legacyCalls };
    report.difference = found;
    fs.writeFileSync(path.join(outFolder, `report-${tag}.json`), JSON.stringify(report, null, 2));
    if (!logsEqual && logsSameMultiset) console.warn("mod scan log messages differ only in order (see the report)");

    expect(found, "the result differs").toBeNull();
    expect(logsSameMultiset, "the scan's log messages differ").toBe(true);
    expect(side.legacyCalls, "legacy calls differ from the reference").toBe(reference.side.legacyCalls);
  });
});
