import { execFileSync } from "node:child_process";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { performance } from "node:perf_hooks";
import { afterAll, describe, expect, it, vi } from "vitest";

import { getNativeBinding } from "../../src/native/loader";

import {
  appDriver,
  chokidarDriver,
  driverTraits,
  rustDriver,
  type WatcherDriver,
  type WatchEvent,
  type WatchIgnore,
  type WatchRoot,
  type WatchSession,
} from "./driver";

/**
 * What chokidar 6 does with the options the app uses (audit s11/audit.md section 7, statements a-o), measured with
 * real file operations in temp folders. The suite is driver-agnostic: it runs against chokidar and, with the addon on,
 * against the Rust watcher core (S11-4a); every case must pass for both, except the documented differences in
 * `driverTraits`. Only event sequences per path are asserted; timing bounds are loose (settle >= 1.8 s, <= 4 s).
 * Cases run concurrently, each in its own temp folder; nothing outside the folders it created is touched.
 */
vi.setConfig({ testTimeout: 60_000 });
// The Rust driver talks to the main-process backend, whose module imports Electron (never used here).
vi.mock("electron", () => ({
  BrowserWindow: { getAllWindows: () => [] },
  ipcMain: {
    removeHandler: () => undefined,
    handle: () => undefined,
    removeAllListeners: () => undefined,
    on: () => undefined,
  },
}));
// With the addon off (WHMM_NATIVE=off or not built) the Rust core is skipped; the app adapter always runs, as chokidar when off.
const drivers: WatcherDriver[] = [chokidarDriver, ...(getNativeBinding() ? [rustDriver] : []), appDriver];

const SETTLE = { stabilityMs: 2000, pollMs: 100 };
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const isWindows = process.platform === "win32";

const roots: string[] = [];
const junctions: string[] = [];
const sessions: WatchSession[] = [];
afterAll(async () => {
  await Promise.all(sessions.splice(0).map((session) => session.close().catch(() => undefined)));
  // A junction is removed as a junction (never recursively), so a cleanup can't walk into its target.
  for (const junction of junctions.splice(0)) {
    try {
      if (isWindows) execFileSync("cmd", ["/c", "rmdir", junction], { stdio: "ignore" });
      else await fs.unlink(junction);
    } catch {
      // Already gone.
    }
  }
  for (const root of roots.splice(0)) await fs.rm(root, { recursive: true, force: true, maxRetries: 3 });
});

const tempRoot = async () => {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-watch-"));
  roots.push(root);
  return root;
};
const write = async (file: string, text = "pack") => {
  await fs.mkdir(path.dirname(file), { recursive: true });
  await fs.writeFile(file, text);
  return file;
};
const root = (folder: string, extra: Partial<WatchRoot> = {}): WatchRoot => ({
  path: folder,
  depth: 0,
  followSymlinks: false,
  settle: SETTLE,
  kind: "mods",
  ...extra,
});
const same = (left: string, right: string) =>
  path.normalize(left).toLowerCase() === path.normalize(right).toLowerCase();
const eventsFor = (session: WatchSession, file: string) => session.events.filter((event) => same(event.path, file));
const sequence = (session: WatchSession, file: string) => eventsFor(session, file).map((event) => event.kind);
const waitFor = async (condition: () => boolean, timeoutMs = 8000) => {
  const deadline = performance.now() + timeoutMs;
  while (!condition()) {
    if (performance.now() > deadline) throw new Error("timed out waiting for a watcher event");
    await sleep(25);
  }
};

for (const driver of drivers) {
  const start = async (roots: WatchRoot[], ignored?: WatchIgnore) => {
    const session = await driver.start({ roots, ignored });
    sessions.push(session);
    await session.ready;
    return session;
  };

  describe.concurrent(`${driver.name} watcher behaviour`, () => {
    // (a)
    it("(a) reports ready once, before any event, and not for files that already exist", async () => {
      const folder = path.join(await tempRoot(), "data");
      await write(path.join(folder, "existing.pack"));
      const session = await start([root(folder)]);
      expect(session.readyCounts).toEqual([1]);
      const readyAt = session.readyAtMs()!;
      await sleep(400);
      expect(session.events).toEqual([]);
      const added = await write(path.join(folder, "new.pack"));
      await waitFor(() => sequence(session, added).length > 0);
      await sleep(1000);
      expect(sequence(session, added)).toEqual(["add"]);
      expect(session.events.every((event) => event.atMs > readyAt)).toBe(true);
      expect(session.readyCounts).toEqual([1]);
      expect(session.errors).toEqual([]);
    });

    // (b)
    it("(b) becomes ready with a missing folder and reports packs of a folder created later (no ignoreInitial)", async () => {
      const base = await tempRoot();
      const missing = path.join(base, "downloads");
      const session = await start([root(missing, { depth: 1, followSymlinks: true, kind: "downloads" })]);
      expect(session.readyCounts).toEqual([1]);
      await fs.mkdir(missing);
      await sleep(300);
      const pack = await write(path.join(missing, "x.pack"));
      await waitFor(() => sequence(session, pack).includes("add"), 10_000);
      await sleep(500);
      expect(sequence(session, pack)).toEqual(["add"]);
    });

    it("(b) a folder two levels below an existing one is ready; chokidar 6 never reports its packs, the Rust watcher does", async () => {
      // The nearest existing ancestor is watched for its child only by chokidar; a deeper chain created later is not
      // followed. Audit section 7 statement (b) holds for a one-level gap only. The Rust core follows the chain.
      const base = await tempRoot();
      const missing = path.join(base, "missing", "downloads");
      const session = await start([root(missing, { depth: 1, followSymlinks: true, kind: "downloads" })]);
      expect(session.readyCounts).toEqual([1]);
      await fs.mkdir(missing, { recursive: true });
      await sleep(1000);
      const pack = await write(path.join(missing, "x.pack"));
      if (driverTraits(driver.name).followsDeepGap) {
        await waitFor(() => sequence(session, pack).includes("add"), 10_000);
        await sleep(500);
        expect(sequence(session, pack)).toEqual(["add"]);
      } else {
        await sleep(4500);
        expect(eventsFor(session, pack)).toEqual([]);
      }
    });

    // (c)
    it("(c) depth 0 reports direct children only", async () => {
      const folder = path.join(await tempRoot(), "data");
      await fs.mkdir(folder, { recursive: true });
      const session = await start([root(folder, { depth: 0 })]);
      const top = await write(path.join(folder, "top.pack"));
      const nested = await write(path.join(folder, "sub", "x.pack"));
      await waitFor(() => sequence(session, top).includes("add"));
      await sleep(2500);
      expect(sequence(session, top)).toEqual(["add"]);
      expect(eventsFor(session, nested)).toEqual([]);
    });

    it("(c) depth 1 reports grandchildren but not deeper packs", async () => {
      const folder = path.join(await tempRoot(), "content");
      await fs.mkdir(path.join(folder, "sub", "sub2"), { recursive: true });
      const session = await start([root(folder, { depth: 1, followSymlinks: true, kind: "content" })]);
      const grandchild = await write(path.join(folder, "sub", "x.pack"));
      const deeper = await write(path.join(folder, "sub", "sub2", "x.pack"));
      await waitFor(() => sequence(session, grandchild).includes("add"));
      await sleep(2500);
      expect(sequence(session, grandchild)).toEqual(["add"]);
      expect(eventsFor(session, deeper)).toEqual([]);
    });

    // (d)
    it("(d) ignores whmm_backups anywhere, non-pack files, and vanilla names in the data root only", async () => {
      const base = await tempRoot();
      const data = path.join(base, "data");
      const modding = path.join(data, "modding");
      const custom = path.join(base, "custom");
      await Promise.all([modding, custom].map((folder) => fs.mkdir(folder, { recursive: true })));
      const session = await start([root(data), root(modding), root(custom, { depth: 1 })], {
        dataFolder: data,
        vanillaPackNames: ["vanilla.pack"],
      });
      const files = {
        vanillaInData: await write(path.join(data, "vanilla.pack")),
        vanillaInModding: await write(path.join(modding, "vanilla.pack")),
        mod: await write(path.join(data, "mod.pack")),
        text: await write(path.join(data, "notes.txt")),
        backup: await write(path.join(custom, "whmm_backups", "old.pack")),
        nestedBackup: await write(path.join(custom, "sub", "whmm_backups", "old.pack")),
        customPack: await write(path.join(custom, "sub", "ok.pack")),
      };
      await waitFor(
        () =>
          sequence(session, files.mod).includes("add") &&
          sequence(session, files.vanillaInModding).includes("add") &&
          sequence(session, files.customPack).includes("add"),
      );
      await sleep(2500);
      expect(sequence(session, files.mod)).toEqual(["add"]);
      expect(sequence(session, files.vanillaInModding)).toEqual(["add"]);
      expect(sequence(session, files.customPack)).toEqual(["add"]);
      for (const ignored of [files.vanillaInData, files.text, files.backup, files.nestedBackup]) {
        expect(eventsFor(session, ignored)).toEqual([]);
      }
    });

    it("(d) the content folder also reports Shogun 2 legacy .bin files", async () => {
      const content = path.join(await tempRoot(), "content");
      await fs.mkdir(path.join(content, "1"), { recursive: true });
      const session = await start([root(content, { depth: 1, followSymlinks: true, kind: "content" })]);
      const legacy = await write(path.join(content, "1", "thing_legacy.bin"));
      const other = await write(path.join(content, "1", "thing.bin"));
      await waitFor(() => sequence(session, legacy).includes("add"));
      await sleep(2300);
      expect(sequence(session, legacy)).toEqual(["add"]);
      expect(eventsFor(session, other)).toEqual([]);
    });

    // (e)
    it("(e) a pack written in chunks over 3 s gives one add, about 2 s after the last write", async () => {
      const folder = path.join(await tempRoot(), "data");
      await fs.mkdir(folder, { recursive: true });
      const session = await start([root(folder)]);
      const pack = path.join(folder, "big.pack");
      let lastWrite = 0;
      for (let chunk = 0; chunk < 6; chunk += 1) {
        await fs.appendFile(pack, Buffer.alloc(4096, chunk));
        lastWrite = performance.now();
        await sleep(600);
      }
      await waitFor(() => sequence(session, pack).includes("add"), 10_000);
      await sleep(1500);
      expect(sequence(session, pack)).toEqual(["add"]);
      const delay = eventsFor(session, pack)[0].atMs - lastWrite;
      // Settle: at least the 2 s threshold minus the time already waited; never long.
      expect(delay).toBeGreaterThanOrEqual(1800 - 600);
      expect(delay).toBeLessThanOrEqual(4000);
    });

    it("an add of a finished file arrives no sooner than the 2 s settle and within 4 s", async () => {
      const folder = path.join(await tempRoot(), "data");
      await fs.mkdir(folder, { recursive: true });
      const session = await start([root(folder)]);
      const pack = path.join(folder, "settled.pack");
      const wroteAt = performance.now();
      await write(pack);
      await waitFor(() => sequence(session, pack).includes("add"));
      const delay = eventsFor(session, pack)[0].atMs - wroteAt;
      expect(delay).toBeGreaterThanOrEqual(1800);
      expect(delay).toBeLessThanOrEqual(4000);
    });

    // (f)
    it("(f) a copy over an existing pack gives one change", async () => {
      const base = await tempRoot();
      const folder = path.join(base, "data");
      const pack = await write(path.join(folder, "a.pack"), "old content");
      const source = await write(path.join(base, "source.pack"), "a much longer replacement of the content");
      const session = await start([root(folder)]);
      const copiedAt = performance.now();
      await fs.copyFile(source, pack);
      await waitFor(() => sequence(session, pack).includes("change"));
      await sleep(1500);
      expect(sequence(session, pack)).toEqual(["change"]);
      expect(eventsFor(session, pack)[0].atMs - copiedAt).toBeGreaterThanOrEqual(1800);
    });

    // (g)
    it("(g) a temp file renamed over an existing pack gives one change, not unlink and add", async () => {
      const folder = path.join(await tempRoot(), "data");
      const pack = await write(path.join(folder, "a.pack"), "old");
      const temp = await write(path.join(folder, "a.pack.tmp"), "replacement with other size");
      const session = await start([root(folder)]);
      await fs.rename(temp, pack);
      await waitFor(() => sequence(session, pack).length > 0);
      await sleep(2500);
      expect(sequence(session, pack)).toEqual(["change"]);
      expect(eventsFor(session, temp)).toEqual([]);
    });

    // (h)
    it("(h) delete and create within 100 ms gives one change", async () => {
      const folder = path.join(await tempRoot(), "data");
      const pack = await write(path.join(folder, "a.pack"), "old");
      const session = await start([root(folder)]);
      await fs.rm(pack);
      await fs.writeFile(pack, "new content of another size");
      await waitFor(() => sequence(session, pack).length > 0);
      await sleep(2500);
      expect(sequence(session, pack)).toEqual(["change"]);
    });

    it("(h) delete, then create after 500 ms gives unlink, then add", async () => {
      const folder = path.join(await tempRoot(), "data");
      const pack = await write(path.join(folder, "a.pack"), "old");
      const session = await start([root(folder)]);
      await fs.rm(pack);
      await sleep(500);
      await fs.writeFile(pack, "new content of another size");
      await waitFor(() => sequence(session, pack).includes("add"), 10_000);
      await sleep(500);
      expect(sequence(session, pack)).toEqual(["unlink", "add"]);
    });

    // (i)
    it("(i) a file removed while its add is settling gives no event", async () => {
      const folder = path.join(await tempRoot(), "data");
      await fs.mkdir(folder, { recursive: true });
      const session = await start([root(folder)]);
      const pack = await write(path.join(folder, "gone.pack"));
      await sleep(700);
      await fs.rm(pack);
      await sleep(3500);
      expect(eventsFor(session, pack)).toEqual([]);
      expect(session.errors).toEqual([]);
    });

    it("(i) a file removed while its change is settling gives unlink only", async () => {
      const folder = path.join(await tempRoot(), "data");
      const pack = await write(path.join(folder, "gone.pack"), "old");
      const session = await start([root(folder)]);
      await fs.writeFile(pack, "changed to another size");
      await sleep(700);
      await fs.rm(pack);
      await waitFor(() => sequence(session, pack).length > 0);
      await sleep(3000);
      expect(sequence(session, pack)).toEqual(["unlink"]);
    });

    // (j)
    it("(j) a rename is an unlink of the old path (after about 100 ms) and an add of the new one", async () => {
      const folder = path.join(await tempRoot(), "data");
      const oldPath = await write(path.join(folder, "old.pack"), "content");
      const newPath = path.join(folder, "new.pack");
      const session = await start([root(folder)]);
      const renamedAt = performance.now();
      await fs.rename(oldPath, newPath);
      await waitFor(() => sequence(session, newPath).includes("add") && sequence(session, oldPath).length > 0, 10_000);
      await sleep(500);
      expect(sequence(session, oldPath)).toEqual(["unlink"]);
      expect(sequence(session, newPath)).toEqual(["add"]);
      expect(eventsFor(session, oldPath)[0].atMs).toBeLessThan(eventsFor(session, newPath)[0].atMs);
      expect(eventsFor(session, newPath)[0].atMs - renamedAt).toBeGreaterThanOrEqual(1800);
    });

    // (k)
    it("(k) with followSymlinks false a file symlink named x.pack is an add, a dangling one is nothing", async (context) => {
      const base = await tempRoot();
      const folder = path.join(base, "data");
      const target = await write(path.join(base, "elsewhere", "target.pack"), "target content");
      await fs.mkdir(folder, { recursive: true });
      const session = await start([root(folder)]);
      const link = path.join(folder, "x.pack");
      const dangling = path.join(folder, "dangling.pack");
      try {
        await fs.symlink(target, link, "file");
        await fs.symlink(path.join(base, "elsewhere", "missing.pack"), dangling, "file");
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== "EPERM") throw error;
        console.log("file symlinks need developer mode or admin on Windows (EPERM): skipped");
        context.skip("creating a file symlink needs privilege (EPERM)");
        return;
      }
      await waitFor(() => sequence(session, link).includes("add"), 10_000);
      await sleep(1500);
      expect(sequence(session, link)).toEqual(["add"]);
      expect(eventsFor(session, dangling)).toEqual([]);
    });

    it("(k) with followSymlinks false a junction is not entered", async () => {
      const base = await tempRoot();
      const folder = path.join(base, "custom");
      const target = path.join(base, "elsewhere");
      await write(path.join(target, "inner.pack"));
      await fs.mkdir(folder, { recursive: true });
      const session = await start([root(folder, { depth: 1 })]);
      const link = path.join(folder, "sub");
      await fs.symlink(target, link, "junction");
      junctions.push(link);
      const sibling = await write(path.join(folder, "sibling.pack"));
      await write(path.join(target, "later.pack"));
      await waitFor(() => sequence(session, sibling).includes("add"));
      await sleep(2500);
      expect(session.events.map((event) => path.basename(event.path))).toEqual(["sibling.pack"]);
    });

    // (l)
    it("(l) with followSymlinks true and no ignore rule a junction content\\<id> is traversed", async () => {
      const base = await tempRoot();
      const content = path.join(base, "content");
      const target = path.join(base, "elsewhere", "id");
      await fs.mkdir(content, { recursive: true });
      await fs.mkdir(target, { recursive: true });
      const link = path.join(content, "123");
      await fs.symlink(target, link, "junction");
      junctions.push(link);
      const session = await start([root(content, { depth: 1, followSymlinks: true, kind: "content" })], { none: true });
      await write(path.join(target, "new.pack"));
      await waitFor(() => session.events.some((event) => event.path.endsWith("new.pack")), 10_000);
      await sleep(1000);
      expect(session.events.map((event) => [event.kind, path.basename(event.path)])).toEqual([["add", "new.pack"]]);
      // Reported through the link, not the target.
      expect(same(session.events[0].path, path.join(link, "new.pack"))).toBe(true);
    });

    it("(l) the app's content ignore rule drops a junction content\\<id>, so it is not traversed (audit statement does not hold)", async () => {
      // The ignore function sees lstat-like stats of the link: not a directory and not named .pack, so it is ignored.
      const base = await tempRoot();
      const content = path.join(base, "content");
      const target = path.join(base, "elsewhere", "id");
      await fs.mkdir(content, { recursive: true });
      await fs.mkdir(target, { recursive: true });
      const link = path.join(content, "123");
      await fs.symlink(target, link, "junction");
      junctions.push(link);
      const session = await start([root(content, { depth: 1, followSymlinks: true, kind: "content" })]);
      await write(path.join(target, "new.pack"));
      const sibling = await write(path.join(content, "456", "real.pack"));
      await waitFor(() => sequence(session, sibling).includes("add"), 10_000);
      await sleep(2500);
      expect(session.events.map((event) => path.basename(event.path))).toEqual(["real.pack"]);
    });

    // (m)
    it("(m) rewriting the same bytes with the same mtime emits at most one change (the app filters it itself)", async () => {
      const folder = path.join(await tempRoot(), "data");
      const pack = await write(path.join(folder, "a.pack"), "same content");
      const before = await fs.stat(pack);
      const session = await start([root(folder)]);
      await fs.writeFile(pack, "same content");
      await fs.utimes(pack, before.atime, before.mtime);
      await sleep(3500);
      expect(sequence(session, pack).length).toBeLessThanOrEqual(1);
      expect(sequence(session, pack).every((kind) => kind === "change")).toBe(true);
    });

    // (n)
    it("(n) no event arrives after close", async () => {
      const folder = path.join(await tempRoot(), "data");
      await fs.mkdir(folder, { recursive: true });
      const session = await start([root(folder)]);
      const pending = await write(path.join(folder, "pending.pack"));
      await sleep(300);
      await session.close();
      const late = await write(path.join(folder, "late.pack"));
      await sleep(3500);
      expect(eventsFor(session, late)).toEqual([]);
      // The add that was still settling when the watcher closed never arrives.
      expect(eventsFor(session, pending)).toEqual([]);
    });

    // (o)
    it.skipIf(!isWindows)("(o) paths arrive with backslashes on Windows", async () => {
      const base = await tempRoot();
      const content = path.join(base, "content");
      await fs.mkdir(path.join(content, "1"), { recursive: true });
      const session = await start([root(content, { depth: 1, followSymlinks: true, kind: "content" })]);
      const pack = await write(path.join(content, "1", "a.pack"));
      await waitFor(() => session.events.length > 0);
      const seen: WatchEvent[] = session.events;
      expect(seen[0].path).toBe(path.win32.normalize(pack));
      expect(seen.every((event) => !event.path.includes("/"))).toBe(true);
    });

    // Polling mode and unsettled watchers.
    it("polling mode (game log list) reports add, change and unlink of game logs only", async () => {
      const folder = await tempRoot();
      const session = await start([root(folder, { followSymlinks: true, settle: null, kind: "log" })]);
      const log = path.join(folder, "script_log_010126_1200.txt");
      const other = path.join(folder, "notes.txt");
      await write(other);
      await write(log, "line\n");
      await waitFor(() => sequence(session, log).includes("add"), 6000);
      await fs.appendFile(log, "more lines\n");
      await waitFor(() => sequence(session, log).includes("change"), 6000);
      await fs.rm(log);
      await waitFor(() => sequence(session, log).includes("unlink"), 6000);
      expect(sequence(session, log)[0]).toBe("add");
      expect(sequence(session, log).at(-1)).toBe("unlink");
      expect(eventsFor(session, other)).toEqual([]);
    });

    it("polling mode does not report a log that already existed (chokidar may give one spurious change)", async () => {
      const folder = await tempRoot();
      const log = await write(path.join(folder, "script_log_010126_1300.txt"), "line\n");
      const session = await start([root(folder, { followSymlinks: true, settle: null, kind: "log" })]);
      await sleep(3200);
      const kinds = sequence(session, log);
      if (driverTraits(driver.name).spuriousInitialPollChange)
        expect(kinds.every((kind) => kind === "change")).toBe(true);
      else expect(kinds).toEqual([]);
      expect(kinds.length).toBeLessThanOrEqual(1);
    });

    it("the saves watcher is not settled: .save add, change and unlink arrive quickly, other files never", async () => {
      const folder = await tempRoot();
      const session = await start([root(folder, { followSymlinks: true, settle: null, kind: "saves" })]);
      const save = path.join(folder, "campaign.save");
      const other = path.join(folder, "campaign.txt");
      const wroteAt = performance.now();
      await write(save, "save");
      await write(other);
      await waitFor(() => sequence(session, save).includes("add"), 4000);
      expect(eventsFor(session, save)[0].atMs - wroteAt).toBeLessThan(1800);
      await fs.writeFile(save, "save with more bytes");
      await waitFor(() => sequence(session, save).includes("change"), 4000);
      await fs.rm(save);
      await waitFor(() => sequence(session, save).includes("unlink"), 4000);
      expect(sequence(session, save)[0]).toBe("add");
      expect(eventsFor(session, other)).toEqual([]);
    });
  });
}
