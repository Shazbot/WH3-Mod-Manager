import * as fsSync from "node:fs";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  injectCopyFailure,
  injectReadFailure,
  injectReadRejection,
  injectWriteFailure,
  nativeActive,
  type WriteFaults,
} from "./configIoFaults";

const env = vi.hoisted(() => ({ root: "" }));
vi.mock("electron", () => ({
  app: {
    getPath: (key: string) => {
      // every folder is a temp folder this test created; anything else must fail, not fall back to a real path
      if (!env.root) throw new Error(`getPath(${key}) called without a test root`);
      if (key === "userData") return path.join(env.root, "userData");
      if (key === "exe") return path.join(env.root, "exe", "app.exe");
      throw new Error(`unexpected getPath(${key})`);
    },
  },
}));

const markerName = ".whmm-test-marker";
const userDataDir = () => path.join(env.root, "userData");
const exeDir = () => path.join(env.root, "exe");
const configPath = () => path.join(userDataDir(), "config.json");
const isWin = process.platform === "win32";

beforeEach(async () => {
  env.root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-config-io-"));
  await fs.writeFile(path.join(env.root, markerName), "");
  await fs.mkdir(userDataDir());
  await fs.mkdir(exeDir());
});

afterEach(async () => {
  vi.restoreAllMocks();
  vi.useRealTimers();
  vi.resetModules();
  const root = env.root;
  env.root = "";
  // delete only the folder this test created, after checking its marker
  if (root && fsSync.existsSync(path.join(root, markerName))) await fs.rm(root, { recursive: true, force: true });
});

const load = async () => {
  vi.stubGlobal("window", {});
  const { default: appData } = await import("../../src/appData");
  const { default: initialState } = await import("../../src/initialAppState");
  const { selectConfigSavePayload } = await import("../../src/config/configSavePayload");
  const { buildAppConfig } = await import("../../src/config/buildAppConfig");
  const functions = await import("../../src/appConfigFunctions");
  functions.configIoSettings.retryDelaysMs = [1, 1];
  appData.hasReadConfig = true;
  appData.currentGame = "wh3";
  const reporter = vi.fn();
  functions.setAppConfigErrorReporter(reporter);
  const payload = (tag: string) =>
    structuredClone(
      selectConfigSavePayload({
        ...initialState,
        currentGame: "wh3" as const,
        loadOrderRuleDisabledPacks: [`${tag}.pack`],
      } as AppState),
    );
  const json = (tag: string) => JSON.stringify(buildAppConfig(payload(tag)));
  return { ...functions, payload, json, reporter };
};

const listTmp = async (dir: string) =>
  (await fs.readdir(dir)).filter((name) => name.endsWith(".tmp") || name.includes(".whmm-tmp-"));

describe("reading", () => {
  it("reports a missing config", async () => {
    const { readAppConfig } = await load();
    expect(await readAppConfig()).toEqual({ status: "missing" });
  });

  it("falls back to the exe-dir copy only when the userData file is missing", async () => {
    const { readAppConfig, json } = await load();
    await fs.writeFile(path.join(exeDir(), "config.json"), json("exe"));
    const result = await readAppConfig();
    expect(result.status).toBe("ok");
    expect(result.status === "ok" && result.path).toBe(path.join(exeDir(), "config.json"));
  });

  it("treats an empty userData file as missing and uses the exe-dir copy", async () => {
    const { readAppConfig, json } = await load();
    await fs.writeFile(configPath(), "");
    await fs.writeFile(path.join(exeDir(), "config.json"), json("exe"));
    const result = await readAppConfig();
    expect(result.status === "ok" && result.path).toBe(path.join(exeDir(), "config.json"));
  });

  it("treats an empty userData file with no exe-dir copy, or an empty one, as missing", async () => {
    const { readAppConfig } = await load();
    await fs.writeFile(configPath(), "");
    expect(await readAppConfig()).toEqual({ status: "missing" });
    await fs.writeFile(path.join(exeDir(), "config.json"), "");
    expect(await readAppConfig()).toEqual({ status: "missing" });
    expect(await fs.readdir(userDataDir())).toEqual(["config.json"]);
  });

  it("does not fall back to the exe-dir copy when the userData file is unreadable", async () => {
    const { readAppConfig, writeAppConfig, payload, json } = await load();
    await fs.writeFile(path.join(exeDir(), "config.json"), json("exe"));
    await fs.mkdir(configPath()); // reading a folder fails with EISDIR
    const result = await readAppConfig();
    expect(result.status).toBe("unreadable");
    expect(result.status === "unreadable" && result.path).toBe(configPath());
    writeAppConfig(payload("a"));
    expect((await fs.stat(configPath())).isDirectory()).toBe(true);
    expect(await fs.readdir(userDataDir())).toEqual(["config.json"]);
  });

  it("treats a non-ENOENT read error as unreadable and blocks every save", async () => {
    const { readAppConfig, writeAppConfig, flushAppConfigWrites, payload, areAppConfigWritesBlocked } = await load();
    await fs.writeFile(configPath(), "KEEP");
    await injectReadFailure(configPath(), "EBUSY");
    expect((await readAppConfig()).status).toBe("unreadable");
    vi.restoreAllMocks();
    expect(areAppConfigWritesBlocked()).toBe(true);
    writeAppConfig(payload("a"));
    await flushAppConfigWrites();
    expect(await fs.readFile(configPath(), "utf8")).toBe("KEEP");
    expect(await fs.readdir(userDataDir())).toEqual(["config.json"]);
    expect(await fs.readdir(exeDir())).toEqual([]);
  });

  it("copies an invalid config byte-for-byte before saving, and never overwrites a backup", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: new Date(2026, 11, 2, 13, 45, 6) });
    const { readAppConfig, writeAppConfig, flushAppConfigWrites, payload } = await load();
    const bad = Buffer.from([0x7b, 0xff, 0xfe, 0x00, 0x22]);
    await fs.writeFile(configPath(), bad);
    const first = await readAppConfig();
    expect(first.status).toBe("invalid");
    const backup = first.status === "invalid" ? first.backupPath : "";
    expect(path.basename(backup)).toBe("config_invalid_20261202-134506.json");
    expect(path.dirname(backup)).toBe(userDataDir());
    expect(Buffer.compare(await fs.readFile(backup), bad)).toBe(0);

    const second = await readAppConfig(); // same second: a suffix instead of an overwrite
    expect(second.status === "invalid" && path.basename(second.backupPath)).toBe(
      "config_invalid_20261202-134506_1.json",
    );

    writeAppConfig(payload("a"));
    await flushAppConfigWrites();
    JSON.parse(await fs.readFile(configPath(), "utf8"));
    expect(Buffer.compare(await fs.readFile(backup), bad)).toBe(0);
  });

  it("treats a failed backup of an invalid config as unreadable and blocks saves", async () => {
    const { readAppConfig, writeAppConfig, flushAppConfigWrites, payload } = await load();
    await fs.writeFile(configPath(), "{ not json");
    await injectCopyFailure("EACCES");
    const result = await readAppConfig();
    vi.restoreAllMocks();
    expect(result.status).toBe("unreadable");
    writeAppConfig(payload("a"));
    await flushAppConfigWrites();
    expect(await fs.readFile(configPath(), "utf8")).toBe("{ not json");
  });
});

describe("backend lookup failure", () => {
  it("a throwing command lookup is unreadable (never missing), blocks every save", async () => {
    const { readAppConfig, writeAppConfig, flushAppConfigWrites, payload, areAppConfigWritesBlocked } = await load();
    const { configIoNative } = await import("../../src/config/appConfigIo");
    await fs.writeFile(configPath(), "KEEP");
    vi.spyOn(configIoNative, "commands").mockImplementation(() => {
      throw new Error("backend lookup exploded");
    });
    const result = await readAppConfig();
    vi.restoreAllMocks();
    expect(result.status).toBe("unreadable");
    expect(result.status === "unreadable" && result.error).toContain("backend lookup exploded");
    expect(areAppConfigWritesBlocked()).toBe(true);
    writeAppConfig(payload("a"));
    await flushAppConfigWrites();
    expect(await fs.readFile(configPath(), "utf8")).toBe("KEEP");
  });
});

describe("writing", () => {
  it("writes the config, the version backup and the exe-dir copy without temp leftovers", async () => {
    const { writeAppConfig, flushAppConfigWrites, payload, json } = await load();
    writeAppConfig(payload("a"));
    await flushAppConfigWrites();
    expect(await fs.readFile(configPath(), "utf8")).toBe(json("a"));
    const names = await fs.readdir(userDataDir());
    expect(names.filter((n) => n.startsWith("config_backup_v"))).toHaveLength(1);
    expect(await listTmp(userDataDir())).toEqual([]);
    if (isWin) expect(await fs.readFile(path.join(exeDir(), "config.json"), "utf8")).toBe(json("a"));
  });

  it("uses a unique temp name per write", async () => {
    const { writeFileSafely } = await import("../../src/config/appConfigIo");
    const real = fsSync.promises.open;
    const names: string[] = [];
    if (!nativeActive()) {
      vi.spyOn(fsSync.promises, "open").mockImplementation(((file: string, ...rest: never[]) => {
        names.push(String(file));
        return (real as (...args: unknown[]) => unknown)(file, ...rest);
      }) as never);
    }
    await fs.writeFile(path.join(userDataDir(), "config_temp.json"), "LEFTOVER");
    const target = configPath();
    await Promise.all([writeFileSafely(target, "one"), writeFileSafely(target, "two")]);
    if (!nativeActive()) {
      expect(new Set(names).size).toBe(2);
      expect(names.every((n) => n.endsWith(".tmp") && !n.endsWith("config_temp.json"))).toBe(true);
    }
    expect(["one", "two"]).toContain(await fs.readFile(target, "utf8"));
    expect(await fs.readFile(path.join(userDataDir(), "config_temp.json"), "utf8")).toBe("LEFTOVER");
    expect(await listTmp(userDataDir())).toEqual([]);
  });

  const steps = ["open", "writeFile", "sync", "rename"] as const;
  it.each(steps)("a failing %s step keeps the old config, removes its temp file and retries", async (step) => {
    const { writeAppConfig, flushAppConfigWrites, payload, json, reporter } = await load();
    await fs.writeFile(configPath(), "OLD");
    // exactly the two failing attempts happen, and the third (final retry) succeeds
    const faults: WriteFaults = { attempts: 0, failures: 2 };
    await injectWriteFailure(configPath(), step, faults);
    writeAppConfig(payload("a"));
    await flushAppConfigWrites();
    expect(faults.attempts).toBe(3);
    expect(await fs.readFile(configPath(), "utf8")).toBe(json("a"));
    expect(await listTmp(userDataDir())).toEqual([]);
    expect(reporter).not.toHaveBeenCalled();
  });

  it.each(steps)("when every %s attempt fails the old config stays and one toast is reported", async (step) => {
    const { writeAppConfig, flushAppConfigWrites, payload, reporter } = await load();
    await fs.writeFile(configPath(), "OLD");
    await injectWriteFailure(configPath(), step, { attempts: 0, failures: Infinity });
    writeAppConfig(payload("a"));
    await flushAppConfigWrites();
    await flushAppConfigWrites(); // a second failing round of the same streak reports nothing more
    expect(await fs.readFile(configPath(), "utf8")).toBe("OLD");
    expect(await listTmp(userDataDir())).toEqual([]);
    expect(reporter).toHaveBeenCalledTimes(1);
    expect(String(reporter.mock.calls[0][0][0])).toContain("simulated");
  });

  it("writes an identical payload later after the first attempt failed", async () => {
    const { writeAppConfig, flushAppConfigWrites, payload, json, hasPendingAppConfigWrites } = await load();
    await injectWriteFailure(configPath(), "rename", { attempts: 0, failures: Infinity });
    writeAppConfig(payload("a"));
    await flushAppConfigWrites();
    expect(hasPendingAppConfigWrites()).toBe(true);
    await expect(fs.stat(configPath())).rejects.toMatchObject({ code: "ENOENT" });
    vi.restoreAllMocks();
    writeAppConfig(payload("a")); // same payload as the one that failed: it must not be skipped as unchanged
    await vi.waitFor(async () => expect(await fs.readFile(configPath(), "utf8")).toBe(json("a")));
  });

  it("flush does one round of attempts and resolves on a permanent failure", async () => {
    const { writeAppConfig, flushAppConfigWrites, payload } = await load();
    const faults: WriteFaults = { attempts: 0, failures: Infinity };
    await injectWriteFailure(configPath(), "rename", faults);
    writeAppConfig(payload("a"));
    await flushAppConfigWrites();
    // 1 attempt + 2 retries for one round, however many flush calls wait on it
    expect(faults.attempts).toBe(3);
    await flushAppConfigWrites(); // nothing active: exactly one more round
    expect(faults.attempts).toBe(6);
  });

  it.skipIf(!isWin)("still writes userData when the exe-dir copy fails", async () => {
    const { writeAppConfig, flushAppConfigWrites, payload, json, reporter } = await load();
    await fs.rm(exeDir(), { recursive: true });
    writeAppConfig(payload("a"));
    await flushAppConfigWrites();
    expect(await fs.readFile(configPath(), "utf8")).toBe(json("a"));
    expect(reporter).not.toHaveBeenCalled();
  });
});

describe("pre-port backup", () => {
  it("copies the config this run read once and never overwrites it, across runs", async () => {
    const first = await load();
    await fs.writeFile(configPath(), first.json("original"));
    expect((await first.readAppConfig()).status).toBe("ok");
    first.writeAppConfig(first.payload("a"));
    await first.flushAppConfigWrites();
    const backupPath = path.join(userDataDir(), "config_backup_pre_rust.json");
    expect(await fs.readFile(backupPath, "utf8")).toBe(first.json("original"));
    first.writeAppConfig(first.payload("b"));
    await first.flushAppConfigWrites();
    expect(await fs.readFile(backupPath, "utf8")).toBe(first.json("original"));

    vi.resetModules(); // a new run
    const second = await load();
    expect((await second.readAppConfig()).status).toBe("ok");
    second.writeAppConfig(second.payload("c"));
    await second.flushAppConfigWrites();
    expect(await fs.readFile(configPath(), "utf8")).toBe(second.json("c"));
    expect(await fs.readFile(backupPath, "utf8")).toBe(first.json("original"));
  });

  it("is not created for a missing, invalid or exe-dir config, and a failure does not block saves", async () => {
    const run = await load();
    run.writeAppConfig(run.payload("a")); // first run: no config.json was read
    await run.flushAppConfigWrites();
    expect(fsSync.existsSync(path.join(userDataDir(), "config_backup_pre_rust.json"))).toBe(false);

    vi.resetModules();
    const next = await load();
    await fs.writeFile(configPath(), next.json("x"));
    expect((await next.readAppConfig()).status).toBe("ok");
    await injectCopyFailure("EACCES");
    next.writeAppConfig(next.payload("b"));
    await next.flushAppConfigWrites();
    expect(await fs.readFile(configPath(), "utf8")).toBe(next.json("b"));
  });
});

describe.skipIf(!nativeActive())("native file I/O", () => {
  const nodeFsSpies = () => [
    vi.spyOn(fsSync.promises, "readFile"),
    vi.spyOn(fsSync.promises, "writeFile"),
    vi.spyOn(fsSync.promises, "open"),
    vi.spyOn(fsSync.promises, "rename"),
    vi.spyOn(fsSync.promises, "copyFile"),
    vi.spyOn(fsSync.promises, "rm"),
  ];

  it("does not touch the Node fs for config reads, writes and backups", async () => {
    const { readConfigFile, writeFileSafely, copyIfAbsent, backUpInvalidConfig } =
      await import("../../src/config/appConfigIo");
    const spies = nodeFsSpies();
    await writeFileSafely(configPath(), "{ not json");
    expect(await readConfigFile(configPath())).toEqual({ status: "ok", data: "{ not json" });
    expect(await readConfigFile(path.join(userDataDir(), "nope.json"))).toEqual({ status: "missing" });
    expect(await copyIfAbsent(configPath(), path.join(userDataDir(), "copy.json"))).toBe(true);
    expect(await copyIfAbsent(configPath(), path.join(userDataDir(), "copy.json"))).toBe(false);
    const backup = await backUpInvalidConfig(configPath());
    expect(path.basename(backup)).toMatch(/^config_invalid_\d{8}-\d{6}\.json$/);
    for (const spy of spies) expect(spy).not.toHaveBeenCalled();
    spies.forEach((spy) => spy.mockRestore());
    expect(await fs.readFile(backup, "utf8")).toBe("{ not json");
    expect(await listTmp(userDataDir())).toEqual([]);
  });

  it("does not touch the Node fs for a whole save cycle", async () => {
    const { readAppConfig, writeAppConfig, flushAppConfigWrites, payload, json } = await load();
    await fs.writeFile(configPath(), json("original"));
    const spies = nodeFsSpies();
    expect((await readAppConfig()).status).toBe("ok");
    writeAppConfig(payload("a"));
    await flushAppConfigWrites();
    // the version backup, the pre-port copy and the config itself all went through Rust
    for (const spy of spies) expect(spy).not.toHaveBeenCalled();
    spies.forEach((spy) => spy.mockRestore());
    expect(await fs.readFile(configPath(), "utf8")).toBe(json("a"));
    expect(await fs.readFile(path.join(userDataDir(), "config_backup_pre_rust.json"), "utf8")).toBe(json("original"));
  });

  it("a rejecting backend read is unreadable (never missing), blocks every save and does not fall back to Node", async () => {
    const { readAppConfig, writeAppConfig, flushAppConfigWrites, payload, areAppConfigWritesBlocked } = await load();
    await fs.writeFile(configPath(), "KEEP");
    await injectReadRejection("backend exploded");
    const nodeRead = vi.spyOn(fsSync.promises, "readFile");
    const result = await readAppConfig();
    expect(result.status).toBe("unreadable");
    expect(result.status === "unreadable" && result.error).toContain("backend exploded");
    expect(nodeRead).not.toHaveBeenCalled();
    vi.restoreAllMocks();
    expect(areAppConfigWritesBlocked()).toBe(true);
    writeAppConfig(payload("a"));
    await flushAppConfigWrites();
    expect(await fs.readFile(configPath(), "utf8")).toBe("KEEP");
  });

  it("a rejecting backend write is a failed attempt that the queue retries", async () => {
    const { writeAppConfig, flushAppConfigWrites, payload, json, reporter } = await load();
    await fs.writeFile(configPath(), "OLD");
    const faults: WriteFaults = { attempts: 0, failures: 2 };
    await injectWriteFailure(configPath(), "writeFile", faults, { rejects: true });
    writeAppConfig(payload("a"));
    await flushAppConfigWrites();
    expect(faults.attempts).toBe(3);
    expect(await fs.readFile(configPath(), "utf8")).toBe(json("a"));
    expect(reporter).not.toHaveBeenCalled();
  });

  it("a Rust-side read error never makes a file invalid", async () => {
    const { readAppConfig } = await load();
    await fs.mkdir(configPath()); // a folder: unreadable in Rust
    const result = await readAppConfig();
    expect(result.status).toBe("unreadable");
    expect((await fs.readdir(userDataDir())).filter((n) => n.startsWith("config_invalid_"))).toEqual([]);
  });
});
