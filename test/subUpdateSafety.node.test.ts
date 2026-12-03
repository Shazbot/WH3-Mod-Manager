import { readFileSync } from "node:fs";

import { describe, expect, it } from "vitest";

const steamWorkerEntrySource = readFileSync(new URL("../src/sub.ts", import.meta.url), "utf8");
const steamWorkerModeSource = readFileSync(new URL("../src/steamWorkerMode.ts", import.meta.url), "utf8");
const webpackMainSource = readFileSync(new URL("../webpack.main.config.js", import.meta.url), "utf8");
const steamWorkerSource = `${steamWorkerEntrySource}\n${steamWorkerModeSource}`;

describe("Steam worker update mode", () => {
  it("does not append update tags to a cwd-relative sublog.txt", () => {
    expect(steamWorkerSource).not.toContain('fs.appendFileSync("sublog.txt"');
  });
});

describe("Steam worker author and dependency lookups", () => {
  it("keeps these helpers in getModsData without standalone modes", () => {
    expect(steamWorkerModeSource).toContain("const getAuthors = (");
    expect(steamWorkerModeSource).toContain("const getDependencies = (");
    expect(steamWorkerModeSource).not.toContain('if (argv[3] == "getAuthors")');
    expect(steamWorkerModeSource).not.toContain('if (argv[3] == "getDependencies")');

    const getModsDataMode = steamWorkerModeSource.slice(
      steamWorkerModeSource.indexOf('if (argv[3] == "getModsData")'),
      steamWorkerModeSource.indexOf('if (argv[3] == "checkState")'),
    );
    expect(getModsDataMode).toContain("getDependencies(client, ids,");
    expect(getModsDataMode).toContain("getAuthors(client, dedupedAuthorIds,");

    for (const liveMode of [
      "justRun",
      "getSubscribedIds",
      "download",
      "unsubscribe",
      "getModsData",
      "checkState",
      "getItems",
      "upload",
      "update",
      "sub",
    ]) {
      expect(steamWorkerModeSource).toContain(`if (argv[3] == "${liveMode}")`);
    }
  });
});

describe("Steam worker executable entry point", () => {
  it("loads Steamworks only when sub.js is the executable module", () => {
    expect(steamWorkerEntrySource).toContain("require.main === module");
    expect(steamWorkerEntrySource).toContain('require("../steamworks")');
    expect(steamWorkerEntrySource).toContain("runSteamWorkerMode(createSteamClient, process.argv, send,");
    expect(steamWorkerEntrySource).not.toContain("import * as steamworksNative");

    const mainGuard = steamWorkerEntrySource.slice(steamWorkerEntrySource.indexOf("if (typeof require"));
    expect(mainGuard.indexOf('require("../steamworks")')).toBeLessThan(mainGuard.indexOf("const createSteamClient"));
    expect(mainGuard.indexOf('require("../steamworks")')).toBeLessThan(mainGuard.indexOf("try {"));
  });

  it("copies the compiled runner beside sub.js", () => {
    expect(webpackMainSource).toMatch(/from: "\.\/temp\/sub\.js", to: "sub\.js"/);
    expect(webpackMainSource).toMatch(/from: "\.\/temp\/steamWorkerMode\.js", to: "steamWorkerMode\.js"/);
  });
});
