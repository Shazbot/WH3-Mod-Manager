import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as VDF from "@node-steam/vdf";
import { afterEach, describe, expect, it } from "vitest";
import cases from "./fixtures/steamWorkshop/subscriptionCases.json";
import { createNativeBackend } from "../src/backend/native";
import { createBackendCommands } from "../src/backend/client";
import { getNativeBinding, resetNativeBindingForTests } from "../src/native/loader";
import { parseWorkshopSubscriptionTimes } from "../src/workshopSubscriptions";
import { steamWorkshopNative } from "../src/utility/steamWorkshopNative";
import { toUtf16Units } from "../src/utility/launchIoNative";

const env = process.env;
const binding = getNativeBinding();
const roots: string[] = [];

afterEach(async () => {
  delete env.WHMM_NATIVE;
  resetNativeBindingForTests();
  await Promise.all(roots.splice(0).map((root) => fs.promises.rm(root, { recursive: true, force: true })));
});

const makeRoot = async () => {
  const root = await fs.promises.mkdtemp(path.join(os.tmpdir(), "whmm-workshop-native-"));
  roots.push(root);
  return root;
};

const nodeRead = async (steamRoot: string, appId: string) => {
  const ids: string[] = [];
  try {
    const login = VDF.parse(await fs.promises.readFile(path.join(steamRoot, "config", "loginusers.vdf"), "utf8")) as {
      users?: Record<string, unknown>;
    };
    const selected = Object.entries(login.users ?? {}).find(([, value]) => {
      if (value === null || typeof value !== "object") return false;
      return String((value as Record<string, unknown>).MostRecent) === "1";
    })?.[0];
    if (selected && /^\d+$/.test(selected)) ids.push(selected);
  } catch {
    // The Node reader tolerates missing or unreadable Steam directories and login metadata.
  }
  try {
    const entries = await fs.promises.readdir(path.join(steamRoot, "userdata"), { withFileTypes: true });
    ids.push(...entries.filter((entry) => entry.isDirectory() && /^\d+$/.test(entry.name)).map((entry) => entry.name));
  } catch {
    // The Node reader tolerates missing or unreadable Steam directories and login metadata.
  }
  const uniqueIds = [...new Set(ids)];
  const subscriptions = new Map<string, number>();
  const diagnostics: { path: string; code?: string }[] = [];
  for (const id of uniqueIds) {
    const file = path.join(steamRoot, "userdata", id, "ugc", `${appId}_subscriptions.vdf`);
    try {
      const parsed = parseWorkshopSubscriptionTimes(await fs.promises.readFile(file, "utf8"));
      for (const [workshopId, milliseconds] of parsed)
        if (!subscriptions.has(workshopId)) subscriptions.set(workshopId, milliseconds);
    } catch (error) {
      const code = (error as NodeJS.ErrnoException).code;
      if (code !== "ENOENT") diagnostics.push({ path: file, code });
    }
  }
  return { userIds: uniqueIds, subscriptions, diagnostics };
};

describe.skipIf(!binding)("Steam Workshop subscription addon parity", () => {
  it("matches the Node lookup over synthetic loginusers and userdata fixtures", async () => {
    const root = await makeRoot();
    await fs.promises.mkdir(path.join(root, "config"), { recursive: true });
    await fs.promises.writeFile(
      path.join(root, "config", "loginusers.vdf"),
      `"users"\n{\n"12"\n{\n"MostRecent" "1"\n}\n"2"\n{\n"MostRecent" "1"\n}\n}\n`,
    );
    // Create reverse lexical order, including a leading-zero id. The selected account stays first; Node sorts these
    // numeric userdata entries lexically when reading the directory.
    for (const id of ["10", "2", "005", "01", "12"]) {
      await fs.promises.mkdir(path.join(root, "userdata", id, "ugc"), { recursive: true });
    }
    await fs.promises.mkdir(path.join(root, "userdata", "005", "ugc", "123_subscriptions.vdf"));
    await fs.promises.writeFile(path.join(root, "userdata", "2", "ugc", "123_subscriptions.vdf"), cases[0].contents);
    await fs.promises.writeFile(
      path.join(root, "userdata", "12", "ugc", "123_subscriptions.vdf"),
      `"subscribedfiles"\n{\n"0"\n{\n"publishedfileid" "2"\n"time_subscribed" 42\n}\n}\n`,
    );
    const expected = await nodeRead(root, "123");
    const backend = createNativeBackend(
      () => {},
      () => {},
    );
    const commands = createBackendCommands((name, argsJson, requestId) =>
      backend.command(name, argsJson, requestId ?? null),
    );
    const actual = await commands.steamWorkshopReadSubscriptions({
      steamInstallPathUnits: toUtf16Units(root),
      appId: "123",
    });
    expect(actual.userIds).toEqual(expected.userIds);
    expect(
      new Map(
        actual.subscriptions.map(({ workshopId, subscribedSeconds }) => {
          if (subscribedSeconds === null) throw new Error("Missing subscription timestamp");
          return [workshopId, subscribedSeconds * 1000];
        }),
      ),
    ).toEqual(expected.subscriptions);
    expect(actual.subscriptions.map(({ workshopId }) => workshopId)).toEqual([...expected.subscriptions.keys()]);
    expect(actual.diagnostics.map(({ path: file, code }) => ({ path: file, code }))).toEqual(expected.diagnostics);
  });

  it("uses the native adapter when loaded and keeps the Node parser available when disabled", () => {
    expect(steamWorkshopNative.commands()).toBeDefined();
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    expect(steamWorkshopNative.commands()).toBeUndefined();
    for (const testCase of cases) {
      expect([...parseWorkshopSubscriptionTimes(testCase.contents)]).toEqual(
        testCase.expected.map(([id, seconds]) => [id, Number(seconds) * 1000]),
      );
    }
  });
});
