import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as nodePath from "node:path";
import { afterEach, expect, it } from "vitest";

import { scanGameLogErrorCount, type GameLogErrorCountEntry } from "../src/gameLogErrorCounts";
import type { GameLogInfo } from "../src/utility/gameLogTypes";

type FixtureStep = {
  mode: "replace" | "append";
  text: string;
  expected: Pick<GameLogErrorCountEntry, "errors" | "resume" | "scannedBytes">;
};
type ErrorCountFixture = {
  version: number;
  cases: {
    name: string;
    fileName: string;
    isScriptLog: boolean;
    steps: FixtureStep[];
  }[];
};

const directories: string[] = [];

afterEach(async () => {
  await Promise.all(directories.splice(0).map((directory) => fs.rm(directory, { recursive: true, force: true })));
});

it("matches the shared game-log error-count and resume fixtures", async () => {
  const fixture = JSON.parse(
    await fs.readFile(new URL("./fixtures/gameLogs/errorCountResume.json", import.meta.url), "utf8"),
  ) as ErrorCountFixture;
  expect(fixture.version).toBe(1);

  for (const testCase of fixture.cases) {
    const directory = await fs.mkdtemp(nodePath.join(os.tmpdir(), "whmm-game-log-error-count-"));
    directories.push(directory);
    const filePath = nodePath.join(directory, testCase.fileName);
    let previous: GameLogErrorCountEntry | undefined;

    for (const [stepIndex, step] of testCase.steps.entries()) {
      const contents = Buffer.from(step.text, "ascii");
      if (step.mode === "replace") await fs.writeFile(filePath, contents);
      else await fs.appendFile(filePath, contents);

      const stats = await fs.stat(filePath);
      const log: GameLogInfo = {
        name: testCase.fileName,
        path: filePath,
        size: stats.size,
        mtimeMs: stepIndex + 1,
        isScriptLog: testCase.isScriptLog,
      };
      if (!testCase.isScriptLog && previous)
        expect(log.size, `${testCase.name}: rewritten lua_mod_log must exceed the prior scan boundary`).toBeGreaterThan(
          previous.scannedBytes,
        );

      const entry = await scanGameLogErrorCount(log, previous);
      expect(
        { errors: entry.errors, resume: entry.resume, scannedBytes: entry.scannedBytes },
        `${testCase.name}, step ${stepIndex + 1}`,
      ).toEqual(step.expected);
      previous = entry;
    }
  }
});
