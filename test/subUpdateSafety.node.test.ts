import { readFileSync } from "node:fs";

import { describe, expect, it } from "vitest";

const steamWorkerSource = readFileSync(new URL("../src/sub.ts", import.meta.url), "utf8");

describe("Steam worker update mode", () => {
  it("does not append update tags to a cwd-relative sublog.txt", () => {
    expect(steamWorkerSource).not.toContain('fs.appendFileSync("sublog.txt"');
  });
});
