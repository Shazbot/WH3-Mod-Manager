import * as fs from "node:fs";
import * as path from "node:path";

import type { HostRunOutcome, runHost as RunHost } from "../../../src/workshopModOptimizer/hostRunner";

/**
 * Deps and fake host of the visual-check tests. S20-2 swaps these deps for the backend command fake
 * (`legacyBackend.ts`); the tests only use the harness.
 */
export const createVisualCheckHarness = (makeDirectory: () => string) => {
  const setup = (versionText: string, checkOutcome: HostRunOutcome) => {
    const directory = makeDirectory();
    const host = path.join(directory, "WH3AssetHost.exe");
    fs.writeFileSync(host, "x");
    const calls: string[][] = [];
    const requests: unknown[] = [];
    const deps = {
      hostExecutablePath: host,
      vanillaFileIndexPath: "C:\\index.bin",
      gameDataFolder: "C:\\game\\data",
      reportsDirectory: path.join(directory, "reports"),
      tempDirectory: path.join(directory, "tmp"),
      hostCacheDirectory: path.join(directory, "cache"),
      ensureVanillaIndex: async () => undefined,
      parentProcessId: 77,
      now: () => 1234,
      runHost: (async (options) => {
        calls.push(options.args);
        if (options.args[0] === "--version") return { kind: "version", text: versionText } as HostRunOutcome;
        requests.push(JSON.parse(fs.readFileSync(options.args[2], "utf8")));
        options.onProgress?.({ type: "progress", stage: "Auditing LODs", item: "a", current: 1, total: 2 });
        return checkOutcome;
      }) as typeof RunHost,
    };
    return { deps, calls, requests, directory };
  };
  return { setup };
};
