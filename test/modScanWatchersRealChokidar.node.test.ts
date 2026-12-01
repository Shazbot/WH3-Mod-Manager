import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { watch, type FSWatcher } from "chokidar";
import { afterEach, expect, it } from "vitest";
import { createWatcherOwner } from "../src/modScanLifecycle";

let root = "";
const open: FSWatcher[] = [];
afterEach(async () => {
  await Promise.all(open.splice(0).map((watcher) => watcher.close()));
  if (root) await fs.rm(root, { recursive: true, force: true, maxRetries: 3 });
  root = "";
});

const ignoreBackups = (file: string) => /whmm_backups/.test(file);

it("the content, data and custom folder watchers (real chokidar, the scan's options) emit ready after whenReady listens", async () => {
  root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-real-chokidar-"));
  const [content, data, custom] = ["content", "data", "custom"].map((name) => path.join(root, name));
  await Promise.all([content, data, custom].map((folder) => fs.mkdir(path.join(folder, "sub"), { recursive: true })));
  await fs.writeFile(path.join(data, "existing.pack"), "pack");
  const owner = createWatcherOwner(() => true);
  const set = owner.create("wh3", data, content, [custom]);
  // Same options as the three watchers of a scan; the listener is attached in the same tick, as the scan does.
  set.watchers.push(
    watch(content, {
      depth: 1,
      ignoreInitial: true,
      ignored: ignoreBackups,
      awaitWriteFinish: { stabilityThreshold: 2000, pollInterval: 100 },
    }),
    watch([data], {
      depth: 0,
      ignoreInitial: true,
      awaitWriteFinish: true,
      followSymlinks: false,
      ignored: ignoreBackups,
    }),
    watch([custom], {
      depth: 1,
      ignoreInitial: true,
      awaitWriteFinish: true,
      followSymlinks: false,
      ignored: ignoreBackups,
    }),
  );
  open.push(...set.watchers);
  owner.install(set);
  await expect(owner.whenReady(set, set.watchers)).resolves.toBe(true);
  await owner.close(set);
  expect(set.watchers).toHaveLength(3);
});

it("a watcher on a folder that does not exist still emits ready", async () => {
  root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-real-chokidar-"));
  const owner = createWatcherOwner(() => true);
  const set = owner.create("wh3", "d", "c", []);
  set.watchers.push(
    watch(path.join(root, "missing", "downloads"), { depth: 1, ignoreInitial: true, awaitWriteFinish: true }),
  );
  open.push(...set.watchers);
  owner.install(set);
  await expect(owner.whenReady(set, set.watchers)).resolves.toBe(true);
});
