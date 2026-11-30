import * as fs from "node:fs";
import { expect, it } from "vitest";
import { getSchemaFileName, getSchemaFilePath } from "../src/schema";
import { supportedGames } from "../src/supportedGames";

// Guards against a game mapping to a schema file that is not bundled (rome2 once did), which silently loads an
// empty schema. Checks existence only, so it runs without the native addon.
it.each(supportedGames)("%s maps to a bundled schema file", (game) => {
  const file = getSchemaFilePath(game);
  expect(fs.existsSync(file), `${getSchemaFileName(game)} is not bundled`).toBe(true);
});
