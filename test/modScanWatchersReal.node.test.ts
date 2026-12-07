import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, expect, it } from "vitest";
import { createWatcherOwner } from "../src/modScanLifecycle";
import { getNativeBinding } from "../src/native/loader";
import { MOD_FOLDER_FILTERS, CONTENT_FOLDER_FILTERS, watchFiles, type WatchHandle } from "../src/utility/watchNative";

// Real watchers through the app adapter: Rust with the addon, chokidar with WHMM_NATIVE=off.
let root = "";
const open: WatchHandle[] = [];
afterEach(async () => {
  await Promise.all(open.splice(0).map((watcher) => watcher.close()));
  if (root) await fs.rm(root, { recursive: true, force: true, maxRetries: 3 });
  root = "";
});

const ignoreBackups = (file: string) => /whmm_backups/.test(file);
const expectedImplementation = () => (getNativeBinding() ? "NativeWatcher" : "FSWatcher");

it("the content, data and custom folder watchers (the scan's options) emit ready after whenReady listens", async () => {
  root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-real-watchers-"));
  const [content, data, custom] = ["content", "data", "custom"].map((name) => path.join(root, name));
  await Promise.all([content, data, custom].map((folder) => fs.mkdir(path.join(folder, "sub"), { recursive: true })));
  await fs.writeFile(path.join(data, "existing.pack"), "pack");
  const owner = createWatcherOwner(() => true);
  const set = owner.create("wh3", data, content, [custom]);
  // Same options as the three watchers of a scan; the listener is attached in the same tick, as the scan does.
  set.watchers.push(
    watchFiles(
      content,
      {
        depth: 1,
        ignoreInitial: true,
        filters: CONTENT_FOLDER_FILTERS,
        awaitWriteFinish: { stabilityThreshold: 2000, pollInterval: 100 },
      },
      ignoreBackups,
    ),
    watchFiles(
      [data],
      { depth: 0, ignoreInitial: true, awaitWriteFinish: true, followSymlinks: false, filters: MOD_FOLDER_FILTERS },
      ignoreBackups,
    ),
    watchFiles(
      [custom],
      { depth: 1, ignoreInitial: true, awaitWriteFinish: true, followSymlinks: false, filters: MOD_FOLDER_FILTERS },
      ignoreBackups,
    ),
  );
  open.push(...set.watchers);
  expect(set.watchers.map((watcher) => watcher.constructor.name)).toEqual(Array(3).fill(expectedImplementation()));
  owner.install(set);
  await expect(owner.whenReady(set, set.watchers)).resolves.toBe(true);
  await owner.close(set);
  expect(set.watchers).toHaveLength(3);
});

it("a watcher on a folder that does not exist still emits ready", async () => {
  root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-real-watchers-"));
  const owner = createWatcherOwner(() => true);
  const set = owner.create("wh3", "d", "c", []);
  set.watchers.push(
    watchFiles(path.join(root, "missing", "downloads"), { depth: 1, ignoreInitial: true, awaitWriteFinish: true }),
  );
  open.push(...set.watchers);
  owner.install(set);
  await expect(owner.whenReady(set, set.watchers)).resolves.toBe(true);
});

it("reports add, change and unlink of packs, applies the ignored callback and sends nothing after close", async () => {
  root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-real-watchers-"));
  await fs.mkdir(path.join(root, "whmm_backups"));
  const seen: string[] = [];
  const watcher = watchFiles(
    root,
    { depth: 1, ignoreInitial: true, filters: MOD_FOLDER_FILTERS },
    (file: string, stats?: { isDirectory(): boolean }) =>
      /whmm_backups/.test(file) || (!!stats && !stats.isDirectory() && !file.endsWith(".pack")),
  );
  open.push(watcher);
  expect(watcher.constructor.name).toBe(expectedImplementation());
  for (const kind of ["add", "change", "unlink"] as const)
    watcher.on(kind, (file) => seen.push(`${kind}:${path.basename(file)}`));
  watcher.on("error", () => undefined);
  await new Promise<void>((resolve) => watcher.on("ready", resolve));
  const waitFor = async (condition: () => boolean) => {
    for (let attempt = 0; attempt < 300 && !condition(); attempt += 1) await new Promise((r) => setTimeout(r, 20));
    expect(seen).toBeDefined();
    expect(condition(), seen.join()).toBe(true);
  };
  await fs.writeFile(path.join(root, "a.pack"), "one");
  await fs.writeFile(path.join(root, "a.txt"), "ignored");
  await fs.writeFile(path.join(root, "whmm_backups", "b.pack"), "ignored");
  await waitFor(() => seen.includes("add:a.pack"));
  await fs.writeFile(path.join(root, "a.pack"), "one and more");
  await waitFor(() => seen.includes("change:a.pack"));
  await fs.rm(path.join(root, "a.pack"));
  await waitFor(() => seen.includes("unlink:a.pack"));
  await new Promise((resolve) => setTimeout(resolve, 300));
  expect(seen.filter((entry) => !entry.endsWith("a.pack"))).toEqual([]);
  await watcher.close();
  const count = seen.length;
  await fs.writeFile(path.join(root, "c.pack"), "after close");
  await new Promise((resolve) => setTimeout(resolve, 400));
  expect(seen).toHaveLength(count);
});
