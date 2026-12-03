import { readFileSync } from "node:fs";

import { describe, expect, it } from "vitest";

const steamWorkerSource = readFileSync(new URL("../src/sub.ts", import.meta.url), "utf8");

describe("Steam worker update mode", () => {
  it("does not append update tags to a cwd-relative sublog.txt", () => {
    expect(steamWorkerSource).not.toContain('fs.appendFileSync("sublog.txt"');
  });
});

describe("Steam worker author and dependency lookups", () => {
  it("keeps these helpers in getModsData without standalone modes", () => {
    expect(steamWorkerSource).toContain("const getAuthors = (");
    expect(steamWorkerSource).toContain("const getDependencies = (");
    expect(steamWorkerSource).not.toContain('if (process.argv[3] == "getAuthors")');
    expect(steamWorkerSource).not.toContain('if (process.argv[3] == "getDependencies")');

    const getModsDataMode = steamWorkerSource.slice(
      steamWorkerSource.indexOf('if (process.argv[3] == "getModsData")'),
      steamWorkerSource.indexOf('if (process.argv[3] == "checkState")'),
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
      expect(steamWorkerSource).toContain(`if (process.argv[3] == "${liveMode}")`);
    }
  });
});
